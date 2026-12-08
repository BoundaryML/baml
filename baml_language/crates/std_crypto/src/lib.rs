#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
mod glue;

use std::sync::PoisonError;

use aes_gcm_siv::aead::{self, Aead, AeadCore, KeyInit, Payload, array::typenum::Unsigned};
use sha2::Digest as _;

use crate::bindings::{
    Bytes, GcThrow, Panic, Root, Scope, crypto::DecryptionFailure, errors::InvalidArgument,
};

pub mod crypto {
    use std::sync::Mutex;

    pub struct Aes256GcmSiv(pub(crate) aes_gcm_siv::Aes256GcmSiv);
    pub struct Aes128GcmSiv(pub(crate) aes_gcm_siv::Aes128GcmSiv);
    pub struct ChaCha20Poly1305(pub(crate) chacha20poly1305::ChaCha20Poly1305);
    pub struct XChaCha20Poly1305(pub(crate) chacha20poly1305::XChaCha20Poly1305);
    pub struct Sha256(pub(crate) Mutex<sha2::Sha256>);
}

/// Per-algorithm display name and RFC length caps shared by `seal` and `open`.
struct Algorithm {
    name: &'static str,
    max_plaintext: u64,
    max_aad: u64,
}

/// RFC 8452 §6 caps both plaintext and AAD at 2^36 bytes.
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

/// RFC 8439 caps plaintext at 2^32 blocks of 64 bytes minus 1 byte.
const CHACHA_MAX_PLAINTEXT: u64 = (1u64 << 38) - 1;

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

fn build_cipher<C: KeyInit>(algorithm: &Algorithm, key: &[u8]) -> Result<C, String> {
    C::new_from_slice(key).map_err(|_| {
        format!(
            "{}: key must be exactly {} bytes, got {}",
            algorithm.name,
            C::key_size(),
            key.len()
        )
    })
}

fn nonce_array<'a, C: AeadCore>(
    algorithm: &Algorithm,
    nonce: &'a [u8],
) -> Result<&'a aead::Nonce<C>, String> {
    <&aead::Nonce<C>>::try_from(nonce).map_err(|_| {
        format!(
            "{}: nonce must be exactly {} bytes, got {}",
            algorithm.name,
            C::NonceSize::USIZE,
            nonce.len()
        )
    })
}

fn seal<C: Aead>(
    algorithm: &Algorithm,
    cipher: &C,
    nonce: &[u8],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, String> {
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
            format!(
                "{}: plaintext ({} bytes) must be at most {} bytes and aad ({} bytes) \
                 at most {} bytes",
                algorithm.name,
                plaintext.len(),
                algorithm.max_plaintext,
                aad.len(),
                algorithm.max_aad
            )
        })
}

enum OpenError {
    InvalidArgument(String),
    DecryptionFailure(String),
}

fn open<C: Aead>(
    algorithm: &Algorithm,
    cipher: &C,
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, OpenError> {
    let nonce = nonce_array::<C>(algorithm, nonce).map_err(OpenError::InvalidArgument)?;
    let tag_len = C::TagSize::USIZE;
    if ciphertext.len() < tag_len {
        return Err(OpenError::DecryptionFailure(format!(
            "ciphertext is shorter than the {tag_len}-byte authentication tag"
        )));
    }
    let tag_len_u64 = u64::try_from(tag_len).unwrap_or(u64::MAX);
    let max_ciphertext = algorithm.max_plaintext.saturating_add(tag_len_u64);
    let ct_len_u64 = u64::try_from(ciphertext.len()).unwrap_or(u64::MAX);
    let aad_len_u64 = u64::try_from(aad.len()).unwrap_or(u64::MAX);
    if ct_len_u64 > max_ciphertext || aad_len_u64 > algorithm.max_aad {
        return Err(OpenError::InvalidArgument(format!(
            "{}: ciphertext ({} bytes) must be at most {max_ciphertext} bytes and \
             aad ({} bytes) at most {} bytes",
            algorithm.name,
            ciphertext.len(),
            aad.len(),
            algorithm.max_aad
        )));
    }
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| OpenError::DecryptionFailure("authentication failed".to_owned()))
}

macro_rules! impl_aead {
    ($mod_name:ident, $cipher:ty, $algorithm:expr) => {
        impl crate::bindings::crypto::$mod_name::Rust for crate::crypto::$mod_name {
            fn new<'s>(
                cx: &mut Scope<'s>,
                key: Root<'s, Bytes>,
            ) -> Result<
                Root<'s, crate::bindings::crypto::$mod_name::Instance>,
                GcThrow<'s, Root<'s, InvalidArgument::Instance>>,
            > {
                let cipher = build_cipher::<$cipher>(&$algorithm, &cx.bytes_as_slice(&key));
                match cipher {
                    Ok(c) => Ok(crate::bindings::crypto::$mod_name::instance(
                        cx,
                        crate::crypto::$mod_name(c),
                    )),
                    Err(message) => Err(GcThrow::Error(
                        cx.root_owned(InvalidArgument::Owned { message }),
                    )),
                }
            }

            fn _encrypt<'s>(
                &self,
                cx: &mut Scope<'s>,
                nonce: Root<'s, Bytes>,
                plaintext: Root<'s, Bytes>,
                aad: Root<'s, Bytes>,
            ) -> Result<Root<'s, Bytes>, GcThrow<'s, Root<'s, InvalidArgument::Instance>>> {
                let sealed = seal(
                    &$algorithm,
                    &self.0,
                    &cx.bytes_as_slice(&nonce),
                    &cx.bytes_as_slice(&plaintext),
                    &cx.bytes_as_slice(&aad),
                );
                match sealed {
                    Ok(ct) => Ok(cx.alloc_bytes(&ct)),
                    Err(message) => Err(GcThrow::Error(
                        cx.root_owned(InvalidArgument::Owned { message }),
                    )),
                }
            }

            fn _decrypt<'s>(
                &self,
                cx: &mut Scope<'s>,
                nonce: Root<'s, Bytes>,
                ciphertext: Root<'s, Bytes>,
                aad: Root<'s, Bytes>,
            ) -> Result<Root<'s, Bytes>, crate::bindings::crypto::$mod_name::DecryptError<'s>> {
                let opened = open(
                    &$algorithm,
                    &self.0,
                    &cx.bytes_as_slice(&nonce),
                    &cx.bytes_as_slice(&ciphertext),
                    &cx.bytes_as_slice(&aad),
                );
                match opened {
                    Ok(pt) => Ok(cx.alloc_bytes(&pt)),
                    Err(OpenError::InvalidArgument(message)) => Err(
                        crate::bindings::crypto::$mod_name::DecryptError::InvalidArgument(
                            cx.root_owned(InvalidArgument::Owned { message }),
                        ),
                    ),
                    Err(OpenError::DecryptionFailure(reason)) => Err(
                        crate::bindings::crypto::$mod_name::DecryptError::DecryptionFailure(
                            cx.root_owned(DecryptionFailure::Owned {
                                algorithm: $algorithm.name.to_owned(),
                                reason,
                            }),
                        ),
                    ),
                }
            }
        }
    };
}

impl_aead!(Aes128GcmSiv, aes_gcm_siv::Aes128GcmSiv, AES_128_GCM_SIV);
impl_aead!(Aes256GcmSiv, aes_gcm_siv::Aes256GcmSiv, AES_256_GCM_SIV);
impl_aead!(
    ChaCha20Poly1305,
    chacha20poly1305::ChaCha20Poly1305,
    CHACHA20_POLY1305
);
impl_aead!(
    XChaCha20Poly1305,
    chacha20poly1305::XChaCha20Poly1305,
    XCHACHA20_POLY1305
);

impl crate::bindings::crypto::Sha256::Rust for crate::crypto::Sha256 {
    fn new<'s>(
        cx: &mut Scope<'s>,
    ) -> Result<Root<'s, crate::bindings::crypto::Sha256::Instance>, Panic<'s>> {
        Ok(crate::bindings::crypto::Sha256::instance(
            cx,
            crate::crypto::Sha256(std::sync::Mutex::new(sha2::Sha256::new())),
        ))
    }

    fn _update<'s>(&self, cx: &mut Scope<'s>, data: Root<'s, Bytes>) -> Result<(), Panic<'s>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update(cx.bytes_as_slice(&data));
        Ok(())
    }

    fn _finish<'s>(&self, cx: &mut Scope<'s>) -> Result<Root<'s, Bytes>, Panic<'s>> {
        let digest = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .finalize_reset();
        Ok(cx.alloc_bytes(&digest[..]))
    }
}
