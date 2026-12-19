use bex_vm_types::{OwnedState, types::Value};
use rand_chacha::ChaCha20Rng;
use rand_core::{RngCore, SeedableRng};
use rand_xoshiro::Xoshiro256PlusPlus as XoshiroRng;

use super::{
    BamlClassRandomChaCha20, BamlClassRandomXoshiro256PlusPlus, BamlNamespaceRandom,
    PackageBamlImpl, copy, view,
};
use crate::{
    BexVm,
    errors::{VmPanic, VmRustFnError},
};

const SEED_LEN: usize = 32;

fn seed_array(seed: &[u8]) -> Result<[u8; SEED_LEN], VmRustFnError> {
    let head = seed.get(..SEED_LEN).ok_or_else(|| {
        VmRustFnError::Panic(VmPanic::UserPanic {
            message: format!(
                "Rng seed must be at least {SEED_LEN} bytes, got {}",
                seed.len()
            ),
        })
    })?;
    let mut arr = [0u8; SEED_LEN];
    arr.copy_from_slice(head);
    Ok(arr)
}

fn byte_count(bytes: i64) -> Result<usize, VmRustFnError> {
    usize::try_from(bytes).map_err(|_| {
        VmRustFnError::Panic(VmPanic::UserPanic {
            message: format!("Rng.random: byte count must be non-negative, got {bytes}"),
        })
    })
}

fn fill<R: RngCore>(state: &OwnedState<R>, n: usize) -> Result<Vec<u8>, VmRustFnError> {
    let mut buf = Vec::new();
    buf.try_reserve(n).map_err(|_| VmPanic::AllocFailure {
        message: format!("Rng.random: allocation of {n} bytes failed"),
    })?;
    buf.resize(n, 0u8);
    state.lock().fill_bytes(&mut buf);
    Ok(buf)
}

fn next_int<R: RngCore>(state: &OwnedState<R>) -> i64 {
    state.lock().next_u64().cast_signed()
}

impl BamlClassRandomXoshiro256PlusPlus for PackageBamlImpl {
    fn _new(vm: &mut BexVm, seed: &[u8]) -> Result<Value, VmRustFnError> {
        let rng = XoshiroRng::from_seed(seed_array(seed)?);
        Ok(copy::random::Xoshiro256PlusPlus {
            payload: Box::new(OwnedState::new(rng)),
        }
        .to_value(vm))
    }

    fn _random(vm: &mut BexVm, rng: &Value, bytes: i64) -> Result<Vec<u8>, VmRustFnError> {
        let n = byte_count(bytes)?;
        let rng = view::random::Xoshiro256PlusPlus {
            instance: vm.as_rust_instance(rng)?,
        };
        fill(rng.payload(), n)
    }

    fn _random_int(vm: &mut BexVm, rng: &Value) -> Result<i64, VmRustFnError> {
        let rng = view::random::Xoshiro256PlusPlus {
            instance: vm.as_rust_instance(rng)?,
        };
        Ok(next_int(rng.payload()))
    }
}

impl BamlClassRandomChaCha20 for PackageBamlImpl {
    fn _new(vm: &mut BexVm, seed: &[u8]) -> Result<Value, VmRustFnError> {
        let rng = ChaCha20Rng::from_seed(seed_array(seed)?);
        Ok(copy::random::ChaCha20 {
            payload: Box::new(OwnedState::new(rng)),
        }
        .to_value(vm))
    }

    fn _random(vm: &mut BexVm, rng: &Value, bytes: i64) -> Result<Vec<u8>, VmRustFnError> {
        let n = byte_count(bytes)?;
        let rng = view::random::ChaCha20 {
            instance: vm.as_rust_instance(rng)?,
        };
        fill(rng.payload(), n)
    }

    fn _random_int(vm: &mut BexVm, rng: &Value) -> Result<i64, VmRustFnError> {
        let rng = view::random::ChaCha20 {
            instance: vm.as_rust_instance(rng)?,
        };
        Ok(next_int(rng.payload()))
    }
}

impl BamlNamespaceRandom for PackageBamlImpl {}
