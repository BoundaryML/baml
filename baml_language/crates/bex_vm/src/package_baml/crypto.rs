use std::sync::Arc;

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
    BamlClassCryptoSha256, BamlClassCryptoXChaCha20Poly1305, BamlNamespaceCrypto, PackageBamlImpl,
    copy, view,
};
use crate::{
    BexVm,
    errors::{VmBamlError, VmRustFnError},
};

const DECRYPTION_FAILURE: baml_base::LangItem = crate::lang_items::BAML_CRYPTO_DECRYPTION_FAILURE;

struct Algorithm {
    name: &'static str,
    max_plaintext: u64,
    max_aad: u64,
}

const AES_128_GCM_SIV: Algorithm = Algorithm {
    name: "AES-128-GCM-SIV",
    max_plaintext: aes_gcm_siv::P_MAX,
    max_aad: aes_gcm_siv::A_MAX,
};

const AES_256_GCM_SIV: Algorithm = Algorithm {
    name: "AES-256-GCM-SIV",
    max_plaintext: aes_gcm_siv::P_MAX,
    max_aad: aes_gcm_siv::A_MAX,
};

const CHACHA_MAX_PLAINTEXT: u64 = (1 << 38) - 1;

const CHACHA20_POLY1305: Algorithm = Algorithm {
    name: "ChaCha20-Poly1305",
    max_plaintext: CHACHA_MAX_PLAINTEXT,
    max_aad: u64::MAX,
};

const XCHACHA20_POLY1305: Algorithm = Algorithm {
    name: "XChaCha20-Poly1305",
    max_plaintext: CHACHA_MAX_PLAINTEXT,
    max_aad: u64::MAX,
};

fn invalid_argument(message: String) -> VmRustFnError {
    VmRustFnError::BamlError(VmBamlError::InvalidArgument { message })
}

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

enum OpenError {
    Invalid(VmRustFnError),
    Rejected(String),
}

fn open<C: Aead>(
    algorithm: &Algorithm,
    cipher: &C,
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, OpenError> {
    let nonce = nonce_array::<C>(algorithm, nonce).map_err(OpenError::Invalid)?;
    let tag_len = C::TagSize::USIZE;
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
        .map_err(|_| OpenError::Rejected("authentication failed".to_string()))
}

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
        Ok(hasher.payload().lock().finalize_reset().to_vec())
    }
}

impl BamlNamespaceCrypto for PackageBamlImpl {}
