use std::{collections::hash_map::DefaultHasher, hash::Hasher as _};

use bex_vm_types::{OwnedState, Value};

use super::{BamlClassHashDefaultHasher, BamlNamespaceHash, PackageBamlImpl, copy, view};
use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
};

/// The hash of everything written so far to `hasher`, a
/// `baml.hash.DefaultHasher`, as the VM's own structural hashing reads it.
pub(super) fn finish_state(vm: &BexVm, hasher: Value) -> Result<u64, VmInternalError> {
    let instance = vm.as_rust_instance(&hasher)?;
    Ok(view::hash::DefaultHasher { instance }
        .payload()
        .lock()
        .finish())
}

/// A fresh `baml.hash.DefaultHasher`, with nothing written to it: the same
/// results in every process.
pub(super) fn new_state(vm: &mut BexVm) -> Value {
    with_hasher(vm, DefaultHasher::new())
}

/// A `baml.hash.DefaultHasher` that computes a map's key hash, for a key
/// whose `Hash` runs BAML code: keyed per process like a native key's hash
/// ([`bex_vm_types::map_key_hasher`]), so both land in the same bucket.
pub(super) fn new_map_key_state(vm: &mut BexVm) -> Value {
    with_hasher(vm, bex_vm_types::map_key_hasher())
}

fn with_hasher(vm: &mut BexVm, hasher: DefaultHasher) -> Value {
    copy::hash::DefaultHasher {
        payload: Box::new(OwnedState::new(hasher)),
    }
    .to_value(vm)
}

impl BamlClassHashDefaultHasher for PackageBamlImpl {
    fn new(vm: &mut BexVm) -> Result<Value, VmRustFnError> {
        Ok(new_state(vm))
    }

    fn _write(vm: &mut BexVm, hasher: &Value, bytes: &[u8]) -> Result<(), VmRustFnError> {
        let instance = vm.as_rust_instance(hasher)?;
        view::hash::DefaultHasher { instance }
            .payload()
            .lock()
            .write(bytes);
        Ok(())
    }

    fn _finish(vm: &mut BexVm, hasher: &Value) -> Result<i64, VmRustFnError> {
        Ok(finish_state(vm, *hasher)?.cast_signed())
    }
}

impl BamlNamespaceHash for PackageBamlImpl {}
