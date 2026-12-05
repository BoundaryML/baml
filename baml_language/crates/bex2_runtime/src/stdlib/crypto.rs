//! Native BEP-092 implementations for `baml.crypto` (`Aes256GcmSiv`,
//! `Aes128GcmSiv`, `ChaCha20Poly1305`, `XChaCha20Poly1305`, and `Sha256`).

use std::sync::{Mutex, PoisonError};

use aes_gcm_siv::aead::{self, Aead, AeadCore, KeyInit, Payload, array::typenum::Unsigned};
use baml_heap2_types::Value;
use bex2_heap::OSWorker;
use sha2::Digest as _;

use super::{
    alloc_baml_rust_class, arg, read_baml_rust_class, throw_baml_error, throw_baml_instance,
    throw_baml_panic, write_out,
};
use crate::ops::read_bytes_slice;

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

fn throw_open_error(w: &mut OSWorker, algorithm: &str, err: OpenError) {
    match err {
        OpenError::InvalidArgument(msg) => throw_baml_error(w, "errors.InvalidArgument", &msg),
        OpenError::DecryptionFailure(reason) => {
            let mark = w.root_mark();
            let algo_val = w.alloc_string(algorithm);
            let r_algo = w.push_root(algo_val);
            let reason_val = w.alloc_string(&reason);
            let cur_algo = w.get_root(r_algo);
            throw_baml_instance(w, "crypto.DecryptionFailure", &[cur_algo, reason_val]);
            w.pop_roots_to(mark);
        }
    }
}

// ============================================================================
// AEAD Ciphers
// ============================================================================

macro_rules! impl_aead_exports {
    (
        class = $dotted_name:literal,
        cipher = $cipher:ty,
        algorithm = $algorithm:expr,
        new = ($new_fn:ident, $new_sym:literal),
        encrypt = ($enc_fn:ident, $enc_sym:literal),
        decrypt = ($dec_fn:ident, $dec_sym:literal)
    ) => {
        #[unsafe(export_name = $new_sym)]
        pub unsafe extern "C" fn $new_fn(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            let w = unsafe { &mut *worker };
            let key = unsafe { read_bytes_slice(arg(argv, 0)) }.unwrap_or(&[]);
            match build_cipher::<$cipher>(&$algorithm, key) {
                Ok(cipher) => {
                    let inst = alloc_baml_rust_class(w, $dotted_name, cipher);
                    unsafe { write_out(out, inst) };
                }
                Err(msg) => {
                    throw_baml_error(w, "errors.InvalidArgument", &msg);
                    unsafe { write_out(out, Value::NULL) };
                }
            }
        }

        #[unsafe(export_name = $enc_sym)]
        pub unsafe extern "C" fn $enc_fn(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            let w = unsafe { &mut *worker };
            let Some(cipher) = (unsafe { read_baml_rust_class::<$cipher>(arg(argv, 0)) }) else {
                throw_baml_panic(w, concat!($dotted_name, "._encrypt: invalid cipher handle"));
                unsafe { write_out(out, Value::NULL) };
                return;
            };
            let sealed = {
                let nonce = unsafe { read_bytes_slice(arg(argv, 1)) }.unwrap_or(&[]);
                let plaintext = unsafe { read_bytes_slice(arg(argv, 2)) }.unwrap_or(&[]);
                let aad = unsafe { read_bytes_slice(arg(argv, 3)) }.unwrap_or(&[]);
                seal(&$algorithm, cipher.as_ref(), nonce, plaintext, aad)
            };
            match sealed {
                Ok(ct) => {
                    let val = w.alloc_bytes(&ct);
                    unsafe { write_out(out, val) };
                }
                Err(msg) => {
                    throw_baml_error(w, "errors.InvalidArgument", &msg);
                    unsafe { write_out(out, Value::NULL) };
                }
            }
        }

        #[unsafe(export_name = $dec_sym)]
        pub unsafe extern "C" fn $dec_fn(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            let w = unsafe { &mut *worker };
            let Some(cipher) = (unsafe { read_baml_rust_class::<$cipher>(arg(argv, 0)) }) else {
                throw_baml_panic(w, concat!($dotted_name, "._decrypt: invalid cipher handle"));
                unsafe { write_out(out, Value::NULL) };
                return;
            };
            let opened = {
                let nonce = unsafe { read_bytes_slice(arg(argv, 1)) }.unwrap_or(&[]);
                let ciphertext = unsafe { read_bytes_slice(arg(argv, 2)) }.unwrap_or(&[]);
                let aad = unsafe { read_bytes_slice(arg(argv, 3)) }.unwrap_or(&[]);
                open(&$algorithm, cipher.as_ref(), nonce, ciphertext, aad)
            };
            match opened {
                Ok(pt) => {
                    let val = w.alloc_bytes(&pt);
                    unsafe { write_out(out, val) };
                }
                Err(err) => {
                    throw_open_error(w, $algorithm.name, err);
                    unsafe { write_out(out, Value::NULL) };
                }
            }
        }
    };
}

impl_aead_exports!(
    class = "crypto.Aes256GcmSiv",
    cipher = aes_gcm_siv::Aes256GcmSiv,
    algorithm = AES_256_GCM_SIV,
    new = (
        baml_crypto_aes256_gcm_siv_new,
        "__baml_rust_M_4_baml_1_6_crypto_12_Aes256GcmSiv_3_new"
    ),
    encrypt = (
        baml_crypto_aes256_gcm_siv_encrypt,
        "__baml_rust_M_4_baml_1_6_crypto_12_Aes256GcmSiv_9__uencrypt"
    ),
    decrypt = (
        baml_crypto_aes256_gcm_siv_decrypt,
        "__baml_rust_M_4_baml_1_6_crypto_12_Aes256GcmSiv_9__udecrypt"
    )
);

impl_aead_exports!(
    class = "crypto.Aes128GcmSiv",
    cipher = aes_gcm_siv::Aes128GcmSiv,
    algorithm = AES_128_GCM_SIV,
    new = (
        baml_crypto_aes128_gcm_siv_new,
        "__baml_rust_M_4_baml_1_6_crypto_12_Aes128GcmSiv_3_new"
    ),
    encrypt = (
        baml_crypto_aes128_gcm_siv_encrypt,
        "__baml_rust_M_4_baml_1_6_crypto_12_Aes128GcmSiv_9__uencrypt"
    ),
    decrypt = (
        baml_crypto_aes128_gcm_siv_decrypt,
        "__baml_rust_M_4_baml_1_6_crypto_12_Aes128GcmSiv_9__udecrypt"
    )
);

impl_aead_exports!(
    class = "crypto.ChaCha20Poly1305",
    cipher = chacha20poly1305::ChaCha20Poly1305,
    algorithm = CHACHA20_POLY1305,
    new = (
        baml_crypto_chacha20_poly1305_new,
        "__baml_rust_M_4_baml_1_6_crypto_16_ChaCha20Poly1305_3_new"
    ),
    encrypt = (
        baml_crypto_chacha20_poly1305_encrypt,
        "__baml_rust_M_4_baml_1_6_crypto_16_ChaCha20Poly1305_9__uencrypt"
    ),
    decrypt = (
        baml_crypto_chacha20_poly1305_decrypt,
        "__baml_rust_M_4_baml_1_6_crypto_16_ChaCha20Poly1305_9__udecrypt"
    )
);

impl_aead_exports!(
    class = "crypto.XChaCha20Poly1305",
    cipher = chacha20poly1305::XChaCha20Poly1305,
    algorithm = XCHACHA20_POLY1305,
    new = (
        baml_crypto_xchacha20_poly1305_new,
        "__baml_rust_M_4_baml_1_6_crypto_17_XChaCha20Poly1305_3_new"
    ),
    encrypt = (
        baml_crypto_xchacha20_poly1305_encrypt,
        "__baml_rust_M_4_baml_1_6_crypto_17_XChaCha20Poly1305_9__uencrypt"
    ),
    decrypt = (
        baml_crypto_xchacha20_poly1305_decrypt,
        "__baml_rust_M_4_baml_1_6_crypto_17_XChaCha20Poly1305_9__udecrypt"
    )
);

// ============================================================================
// Sha256
// ============================================================================

/// `baml.crypto.Sha256.new() -> Sha256 throws never` (SYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_6_crypto_6_Sha256_3_new")]
pub unsafe extern "C" fn baml_crypto_sha256_new(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let inst = alloc_baml_rust_class(w, "crypto.Sha256", Mutex::new(sha2::Sha256::new()));
    unsafe { write_out(out, inst) };
}

/// `baml.crypto.Sha256._update(self, data: uint8array) -> void throws never` (SYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_6_crypto_6_Sha256_8__uupdate")]
pub unsafe extern "C" fn baml_crypto_sha256_update(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some(hasher) = (unsafe { read_baml_rust_class::<Mutex<sha2::Sha256>>(arg(argv, 0)) })
    else {
        throw_baml_panic(w, "crypto.Sha256._update: invalid hasher handle");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let data = unsafe { read_bytes_slice(arg(argv, 1)) }.unwrap_or(&[]);
    hasher
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .update(data);
    unsafe { write_out(out, Value::NULL) };
}

/// `baml.crypto.Sha256._finish(self) -> uint8array throws never` (SYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_6_crypto_6_Sha256_8__ufinish")]
pub unsafe extern "C" fn baml_crypto_sha256_finish(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some(hasher) = (unsafe { read_baml_rust_class::<Mutex<sha2::Sha256>>(arg(argv, 0)) })
    else {
        throw_baml_panic(w, "crypto.Sha256._finish: invalid hasher handle");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let digest = hasher
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .finalize_reset();
    let val = w.alloc_bytes(&digest[..]);
    unsafe { write_out(out, val) };
}
