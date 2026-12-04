use super::{BamlNamespaceSys, PackageBamlImpl};
use crate::{errors::VmRustFnError, vm::BexVm};

impl BamlNamespaceSys for PackageBamlImpl {
    fn argv(vm: &mut BexVm) -> Result<Vec<bex_str::BexStr>, VmRustFnError> {
        Ok(vm
            .argv
            .iter()
            .map(|s| bex_str::BexStr::from(s.as_str()))
            .collect())
    }
}
