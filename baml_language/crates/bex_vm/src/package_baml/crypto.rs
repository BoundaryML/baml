//! `baml.crypto` ciphers and hashes (`rust function`).
//!
//! The AES-GCM-SIV ciphers are backed by the `aes-gcm-siv` crate and `Sha256` by
//! the `sha2` crate. Every class here is a `rust class`, which puts its
//! state out of BAML's reach: only the class's own functions create one.
//!
//! Crate types that share a name with the BAML class wrapping them are written
//! out in full (`aes_gcm_siv::Aes256GcmSiv`, `sha2::Sha256`) so they are never
//! ambiguous with the generated `view::crypto::` / `copy::crypto::` shells.
//!
//! # Ciphers
//!
//! A cipher instance holds the expanded cipher, so the AES key schedule is
//! derived once at `new` rather than per message, and the raw key never becomes
//! a BAML value. A wrong-length key cannot get past `new`.
//!
//! ## Error split
//!
//! `baml.errors.InvalidArgument` means the call was malformed: a wrong-length
//! nonce, or an input past an RFC 8452 size cap. That is a bug in the calling
//! program, independent of the ciphertext's contents.
//! `baml.crypto.DecryptionFailure` means this ciphertext did not authenticate.
//! The two never overlap, so a caller can retry the first and must not retry the
//! second.
//!
//! # Hashes
//!
//! A hasher instance holds its compression state behind a mutex. Feeding and
//! finishing both need `&mut` on the hasher, but a native reaches the state
//! through a shared borrow of the instance, so mutation has to go through
//! interior mutability, and concurrent `update` calls on one hasher across
//! `spawn` fibers must be serialized rather than racing on the compression
//! state.

use std::sync::{Arc, Mutex, PoisonError};

use aes_gcm_siv::aead::{
    Aead, AeadCore, KeyInit, Payload,
    array::typenum::Unsigned,
    {self},
};
use bex_heap::TlabHolder;
use bex_vm_types::types::Value;
use sha2::Digest;

use super::{
    BamlClassCryptoAes128GcmSiv, BamlClassCryptoAes256GcmSiv, BamlClassCryptoChaCha20Poly1305,
    BamlClassCryptoHmacSha256, BamlClassCryptoRsaSha256, BamlClassCryptoSha256,
    BamlClassCryptoXChaCha20Poly1305, BamlNamespaceCrypto, PackageBamlImpl, copy, view,
};
use crate::{
    BexVm,
    errors::{VmBamlError, VmRustFnError},
};

/// Fully-qualified name of the class thrown when a ciphertext is rejected.
const DECRYPTION_FAILURE: baml_base::LangItem = crate::lang_items::BAML_CRYPTO_DECRYPTION_FAILURE;

/// Fully-qualified name of the class thrown when key material cannot be parsed or validated.
const INVALID_KEY: baml_base::LangItem = crate::lang_items::BAML_CRYPTO_INVALID_KEY;

/// Minimum RSA modulus size in bytes for RSASSA-PKCS1-v1_5 with SHA-256:
/// 11 bytes of minimum PKCS#1 v1.5 padding + 19 bytes SHA-256 `DigestInfo` prefix
/// + 32 bytes SHA-256 digest = 62 bytes.
const RSA_SHA256_MIN_MODULUS_BYTES: usize = 62;

/// The per-algorithm facts the shared seal and open paths report on.
///
/// Key, nonce, and tag lengths are not here: they come from the cipher type's
/// own associated types, so they cannot drift from the implementation. Only the
/// display name and the standard's length caps have to be stated.
struct Algorithm {
    /// Name reported in `InvalidArgument` messages and `DecryptionFailure.algorithm`.
    name: &'static str,
    /// Longest plaintext the standard permits, in bytes.
    max_plaintext: u64,
    /// Longest associated data the standard permits, in bytes.
    max_aad: u64,
}

/// RFC 8452 §6 caps both the plaintext and the associated data at 2^36 bytes.
const AES_128_GCM_SIV: Algorithm = Algorithm {
    name: "AES-128-GCM-SIV",
    max_plaintext: aes_gcm_siv::P_MAX,
    max_aad: aes_gcm_siv::A_MAX,
};

/// See [`AES_128_GCM_SIV`]; the caps do not depend on the key size.
const AES_256_GCM_SIV: Algorithm = Algorithm {
    name: "AES-256-GCM-SIV",
    max_plaintext: aes_gcm_siv::P_MAX,
    max_aad: aes_gcm_siv::A_MAX,
};

/// The first plaintext length at which the stream cipher's 32-bit block counter
/// would wrap: 2^32 blocks of 64 bytes. `chacha20poly1305` rejects at exactly
/// this bound, so the largest accepted plaintext is one byte below it.
const CHACHA_MAX_PLAINTEXT: u64 = (1 << 38) - 1;

/// RFC 8439 bounds the plaintext by that counter and puts no practical cap on
/// associated data, whose length only has to fit the `u64` the Poly1305 length
/// block encodes.
const CHACHA20_POLY1305: Algorithm = Algorithm {
    name: "ChaCha20-Poly1305",
    max_plaintext: CHACHA_MAX_PLAINTEXT,
    max_aad: u64::MAX,
};

/// See [`CHACHA20_POLY1305`]; the extended nonce changes how the subkey is
/// derived, not the message caps.
const XCHACHA20_POLY1305: Algorithm = Algorithm {
    name: "XChaCha20-Poly1305",
    max_plaintext: CHACHA_MAX_PLAINTEXT,
    max_aad: u64::MAX,
};

fn invalid_argument(message: String) -> VmRustFnError {
    VmRustFnError::BamlError(VmBamlError::InvalidArgument { message })
}

/// Expand `key` into a cipher, rejecting a key that is not the algorithm's key
/// length.
///
/// This is the only path to a `baml.crypto` cipher instance, so every cipher
/// that exists was built from a correctly sized key.
fn build_cipher<C: KeyInit>(algorithm: &Algorithm, key: &[u8]) -> Result<C, VmRustFnError> {
    C::new_from_slice(key).map_err(|_| {
        invalid_argument(format!(
            "{}: key must be exactly {} bytes, got {}",
            algorithm.name,
            C::key_size(),
            key.len()
        ))
    })
}

/// Borrow `nonce` as the fixed-size nonce `C` takes, rejecting any other length.
///
/// The expected length comes from `C::NonceSize`, so the 12-byte and 24-byte
/// ciphers share this one check and neither can drift from its cipher.
fn nonce_array<'a, C: AeadCore>(
    algorithm: &Algorithm,
    nonce: &'a [u8],
) -> Result<&'a aead::Nonce<C>, VmRustFnError> {
    <&aead::Nonce<C>>::try_from(nonce).map_err(|_| {
        invalid_argument(format!(
            "{}: nonce must be exactly {} bytes, got {}",
            algorithm.name,
            C::NonceSize::USIZE,
            nonce.len()
        ))
    })
}

/// Encrypt `plaintext`, returning the ciphertext with its tag appended.
fn seal<C: Aead>(
    algorithm: &Algorithm,
    cipher: &C,
    nonce: &[u8],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, VmRustFnError> {
    let nonce = nonce_array::<C>(algorithm, nonce)?;
    cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| {
            // An over-long plaintext or aad is the only encryption failure mode
            // either family has: both reject on their own caps before touching
            // the message, and the postfix-tag `encrypt_in_place` wrapper around
            // that cannot fail for the `Vec` buffer `Aead::encrypt` hands it.
            invalid_argument(format!(
                "{}: plaintext ({} bytes) must be at most {} bytes and aad ({} bytes) \
                 at most {} bytes",
                algorithm.name,
                plaintext.len(),
                algorithm.max_plaintext,
                aad.len(),
                algorithm.max_aad
            ))
        })
}

/// Why an authenticated-decryption attempt produced no plaintext.
///
/// Split out from `VmRustFnError` because a rejection has to be reported as a
/// `DecryptionFailure` instance, which cannot be allocated while the cipher's
/// heap instance is still borrowed. [`open`] classifies the failure and the
/// caller allocates once the borrow is released.
enum OpenError {
    /// The call was malformed independently of the ciphertext's contents.
    Invalid(VmRustFnError),
    /// The ciphertext was rejected, with a coarse reason.
    Rejected(String),
}

/// Authenticate and decrypt `ciphertext`.
fn open<C: Aead>(
    algorithm: &Algorithm,
    cipher: &C,
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, OpenError> {
    let nonce = nonce_array::<C>(algorithm, nonce).map_err(OpenError::Invalid)?;
    let tag_len = C::TagSize::USIZE;
    // Reported separately from a tag mismatch because it is a fact the caller
    // already holds. A ciphertext's length is public and attacker-chosen, so
    // naming it reveals nothing, while "authentication failed" would point a
    // caller at a key mismatch instead.
    if ciphertext.len() < tag_len {
        return Err(OpenError::Rejected(format!(
            "ciphertext is shorter than the {tag_len}-byte authentication tag"
        )));
    }
    let max_ciphertext = algorithm.max_plaintext.saturating_add(tag_len as u64);
    if ciphertext.len() as u64 > max_ciphertext || aad.len() as u64 > algorithm.max_aad {
        return Err(OpenError::Invalid(invalid_argument(format!(
            "{}: ciphertext ({} bytes) must be at most {max_ciphertext} bytes and \
             aad ({} bytes) at most {} bytes",
            algorithm.name,
            ciphertext.len(),
            aad.len(),
            algorithm.max_aad
        ))));
    }
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        // Every remaining rejection is a tag-verification failure. Which of the
        // key, nonce, aad, or ciphertext was wrong is not reported: an
        // implementation that distinguished them would be a decryption oracle.
        .map_err(|_| OpenError::Rejected("authentication failed".to_string()))
}

/// Convert an [`OpenError`] into the error the BAML `decrypt` contract declares,
/// allocating the `DecryptionFailure` instance when the ciphertext was rejected.
fn open_error(vm: &mut BexVm, algorithm: &str, err: OpenError) -> VmRustFnError {
    let reason = match err {
        OpenError::Invalid(e) => return e,
        OpenError::Rejected(reason) => reason,
    };
    let class_ptr = vm.lang_object(DECRYPTION_FAILURE);
    let algorithm = Value::object(vm.alloc_string(algorithm.to_string()));
    let reason = Value::object(vm.alloc_string(reason));
    VmRustFnError::thrown_fresh(Value::object(
        vm.alloc_instance(class_ptr, vec![algorithm, reason]),
    ))
}

// =========================================================================
// AEAD ciphers
// =========================================================================

/// Implement one BAML AEAD class over its backing cipher type.
///
/// Every cipher's `new` / `_encrypt` / `_decrypt` bodies are identical; only
/// the generated class trait, the class shell, the cipher type, and the
/// [`Algorithm`] descriptor differ. Each class has its own generated trait,
/// so a blanket impl cannot express this and a macro is what keeps the four
/// from drifting apart the way four hand-written copies would.
macro_rules! impl_aead_class {
    ($class_trait:ident, $class:ident, $cipher:ty, $algorithm:expr) => {
        impl $class_trait for PackageBamlImpl {
            fn new(vm: &mut BexVm, key: &[u8]) -> Result<Value, VmRustFnError> {
                let cipher: $cipher = build_cipher(&$algorithm, key)?;
                Ok(copy::crypto::$class {
                    payload: Arc::new(cipher),
                }
                .to_value(vm))
            }

            fn _encrypt(
                vm: &mut BexVm,
                cipher: &Value,
                nonce: &[u8],
                plaintext: &[u8],
                aad: &[u8],
            ) -> Result<Vec<u8>, VmRustFnError> {
                let cipher = view::crypto::$class {
                    instance: vm.as_rust_instance(cipher)?,
                };
                seal(
                    &$algorithm,
                    cipher.payload().as_ref(),
                    nonce,
                    plaintext,
                    aad,
                )
            }

            fn _decrypt(
                vm: &mut BexVm,
                cipher: &Value,
                nonce: &[u8],
                ciphertext: &[u8],
                aad: &[u8],
            ) -> Result<Vec<u8>, VmRustFnError> {
                // The view borrows `vm` shared-ly, so decryption runs in an
                // inner scope. `open_error` needs `&mut vm` to allocate the
                // `DecryptionFailure` instance, which cannot coexist with that
                // borrow.
                let opened = {
                    let view = view::crypto::$class {
                        instance: vm.as_rust_instance(cipher)?,
                    };
                    open(&$algorithm, view.payload().as_ref(), nonce, ciphertext, aad)
                };
                opened.map_err(|e| open_error(vm, $algorithm.name, e))
            }
        }
    };
}

impl_aead_class!(
    BamlClassCryptoAes128GcmSiv,
    Aes128GcmSiv,
    aes_gcm_siv::Aes128GcmSiv,
    AES_128_GCM_SIV
);
impl_aead_class!(
    BamlClassCryptoAes256GcmSiv,
    Aes256GcmSiv,
    aes_gcm_siv::Aes256GcmSiv,
    AES_256_GCM_SIV
);
impl_aead_class!(
    BamlClassCryptoChaCha20Poly1305,
    ChaCha20Poly1305,
    chacha20poly1305::ChaCha20Poly1305,
    CHACHA20_POLY1305
);
impl_aead_class!(
    BamlClassCryptoXChaCha20Poly1305,
    XChaCha20Poly1305,
    chacha20poly1305::XChaCha20Poly1305,
    XCHACHA20_POLY1305
);

// =========================================================================
// Sha256
// =========================================================================

// A hasher's state is the VM's own (`OwnedState`): a deep copy of a hasher
// is a second, independent digest in progress.

impl BamlClassCryptoSha256 for PackageBamlImpl {
    fn new(vm: &mut BexVm) -> Result<Value, VmRustFnError> {
        Ok(copy::crypto::Sha256 {
            payload: Box::new(bex_vm_types::OwnedState::new(sha2::Sha256::new())),
        }
        .to_value(vm))
    }

    fn _update(vm: &mut BexVm, hasher: &Value, data: &[u8]) -> Result<(), VmRustFnError> {
        let hasher = view::crypto::Sha256 {
            instance: vm.as_rust_instance(hasher)?,
        };
        hasher.payload().lock().update(data);
        Ok(())
    }

    fn _finish(vm: &mut BexVm, hasher: &Value) -> Result<Vec<u8>, VmRustFnError> {
        let hasher = view::crypto::Sha256 {
            instance: vm.as_rust_instance(hasher)?,
        };
        // `finalize_reset` rather than `finalize` because the BAML contract says
        // `finish` leaves the hasher ready for a new message. `finalize` would
        // need to consume the hasher, which the instance cannot give up.
        Ok(hasher.payload().lock().finalize_reset().to_vec())
    }
}

// =========================================================================
// HmacSha256
// =========================================================================

struct HmacSha256State(Mutex<hmac::Hmac<sha2::Sha256>>);

impl bex_vm_types::BexRustData for HmacSha256State {
    fn measure(&self, _meter: &mut bex_vm_types::Meter) {
        // `Hmac<Sha256>` is entirely inline; `Meter::shared` already counts
        // the `Arc<HmacSha256State>` allocation itself.
    }
}

fn build_hmac_sha256(key: &[u8]) -> hmac::Hmac<sha2::Sha256> {
    <hmac::Hmac<sha2::Sha256> as hmac::Mac>::new_from_slice(key)
        .expect("HMAC-SHA256 accepts keys of any length")
}

impl BamlClassCryptoHmacSha256 for PackageBamlImpl {
    fn new(vm: &mut BexVm, key: &[u8]) -> Result<Value, VmRustFnError> {
        let payload: Arc<dyn bex_vm_types::BexRustData> =
            Arc::new(HmacSha256State(Mutex::new(build_hmac_sha256(key))));
        Ok(copy::crypto::HmacSha256 { payload }.to_value(vm))
    }

    fn _update(vm: &mut BexVm, hasher: &Value, data: &[u8]) -> Result<(), VmRustFnError> {
        let hasher = view::crypto::HmacSha256 {
            instance: vm.as_rust_instance(hasher)?,
        };
        let state = hasher.payload::<HmacSha256State>();
        let mut guard = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        hmac::Mac::update(&mut *guard, data);
        Ok(())
    }

    fn _finish(vm: &mut BexVm, hasher: &Value) -> Result<Vec<u8>, VmRustFnError> {
        let hasher = view::crypto::HmacSha256 {
            instance: vm.as_rust_instance(hasher)?,
        };
        let state = hasher.payload::<HmacSha256State>();
        let mut guard = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(hmac::Mac::finalize_reset(&mut *guard).into_bytes().to_vec())
    }
}

// =========================================================================
// RsaSha256
// =========================================================================

struct RsaSha256State {
    key: rsa::pkcs1v15::SigningKey<sha2::Sha256>,
    /// Heap bytes retained by the RSA private key integers and `DigestInfo`
    /// prefix beyond the `Arc<RsaSha256State>` allocation itself.
    retained_bytes: usize,
}

impl bex_vm_types::BexRustData for RsaSha256State {
    fn measure(&self, meter: &mut bex_vm_types::Meter) {
        meter.bytes(self.retained_bytes);
    }
}

/// Retained heap footprint of `private_key` plus the 19-byte SHA-256
/// `DigestInfo` prefix owned by `rsa::pkcs1v15::SigningKey<sha2::Sha256>`.
fn rsa_key_retained_bytes(private_key: &rsa::RsaPrivateKey) -> usize {
    use rsa::traits::{PrivateKeyParts, PublicKeyParts};

    let mut total = 19usize; // SHA-256 DigestInfo OID prefix
    total = total.saturating_add(private_key.n().bits().div_ceil(8));
    total = total.saturating_add(private_key.e().bits().div_ceil(8));
    total = total.saturating_add(private_key.d().bits().div_ceil(8));
    for prime in private_key.primes() {
        total = total.saturating_add(prime.bits().div_ceil(8));
    }
    if let Some(dp) = private_key.dp() {
        total = total.saturating_add(dp.bits().div_ceil(8));
    }
    if let Some(dq) = private_key.dq() {
        total = total.saturating_add(dq.bits().div_ceil(8));
    }
    if let Some(qinv) = private_key.qinv() {
        total = total.saturating_add(qinv.bits().div_ceil(8));
    }
    total
}

fn parse_rsa_pkcs8_pem(pem: &str) -> Result<RsaSha256State, String> {
    let private_key = <rsa::RsaPrivateKey as rsa::pkcs8::DecodePrivateKey>::from_pkcs8_pem(pem)
        .map_err(|e| format!("RSA-SHA256: invalid PKCS#8 PEM private key: {e}"))?;
    private_key
        .validate()
        .map_err(|e| format!("RSA-SHA256: invalid RSA private key: {e}"))?;
    let modulus_bytes = rsa::traits::PublicKeyParts::size(&private_key);
    if modulus_bytes < RSA_SHA256_MIN_MODULUS_BYTES {
        return Err(format!(
            "RSA-SHA256: RSA modulus too small ({modulus_bytes} bytes, need at least \
             {RSA_SHA256_MIN_MODULUS_BYTES} bytes)"
        ));
    }
    let retained_bytes = rsa_key_retained_bytes(&private_key);
    let key = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(private_key);
    Ok(RsaSha256State {
        key,
        retained_bytes,
    })
}

fn invalid_key(vm: &mut BexVm, message: String) -> VmRustFnError {
    let class_ptr = vm.lang_object(INVALID_KEY);
    let message = Value::object(vm.alloc_string(message));
    VmRustFnError::thrown_fresh(Value::object(vm.alloc_instance(class_ptr, vec![message])))
}

impl BamlClassCryptoRsaSha256 for PackageBamlImpl {
    fn from_pkcs8_pem(vm: &mut BexVm, pem: &bex_str::BexStr) -> Result<Value, VmRustFnError> {
        let state = match parse_rsa_pkcs8_pem(pem.as_str()) {
            Ok(state) => state,
            Err(message) => return Err(invalid_key(vm, message)),
        };
        let payload: Arc<dyn bex_vm_types::BexRustData> = Arc::new(state);
        Ok(copy::crypto::RsaSha256 { payload }.to_value(vm))
    }

    fn sign(vm: &mut BexVm, signer: &Value, data: &[u8]) -> Result<Vec<u8>, VmRustFnError> {
        let signer = view::crypto::RsaSha256 {
            instance: vm.as_rust_instance(signer)?,
        };
        let state = signer.payload::<RsaSha256State>();
        let sig: rsa::pkcs1v15::Signature = rsa::signature::Signer::sign(&state.key, data);
        Ok(rsa::signature::SignatureEncoding::to_bytes(&sig).into_vec())
    }
}

impl BamlNamespaceCrypto for PackageBamlImpl {}
