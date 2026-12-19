use bex_vm_types::{HeapPtr, Object, PermitProof};
use btel_types::{FunctionId, FunctionMetadata, FunctionMetadataTable};

use crate::BexHeap;

impl BexHeap {
    pub fn named_span_function_id(
        &self,
        name: &str,
    ) -> Result<FunctionId, btel_types::FunctionIdExhausted> {
        let mut definitions = self
            .span_definitions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = definitions.get(name) {
            return Ok(*id);
        }
        let id = self.functions.allocate_id()?;
        definitions.insert(name.to_owned(), id);
        Ok(id)
    }

    pub fn allocate_host_function_id(&self) -> Result<FunctionId, btel_types::FunctionIdExhausted> {
        self.functions.allocate_id()
    }

    #[inline]
    pub unsafe fn register_telemetry_function(&self, ptr: HeapPtr) -> Option<FunctionId> {
        let Object::Function(function) = (unsafe { ptr.get() }) else {
            return None;
        };
        let id = function.telemetry_function_id?;
        self.functions
            .register(id, ptr, &function.telemetry_registration);
        Some(id)
    }

    pub fn function_metadata(
        &self,
        _proof: PermitProof<'_>,
        id: FunctionId,
    ) -> Option<FunctionMetadata> {
        let ptr = self.functions.get(id)?;
        let Object::Function(function) = (unsafe { ptr.get() }) else {
            unreachable!("function lookup contains a non-function")
        };
        debug_assert_eq!(function.telemetry_function_id, Some(id));
        function.runtime_metadata()
    }

    pub fn function_metadata_snapshot(&self, _proof: PermitProof<'_>) -> FunctionMetadataTable {
        let mut functions: Vec<_> = self
            .functions
            .references()
            .into_iter()
            .map(|ptr| {
                let Object::Function(function) = (unsafe { ptr.get() }) else {
                    unreachable!("function lookup contains a non-function")
                };
                function
                    .runtime_metadata()
                    .expect("registered function has an ID")
            })
            .collect();
        functions.sort_unstable_by_key(|metadata| metadata.function_id);
        FunctionMetadataTable { functions }
    }

    pub fn static_function_metadata(&self) -> FunctionMetadataTable {
        let functions = (0..self.compile_time_len())
            .filter_map(|index| match self.compile_time_object(index) {
                Object::Function(function) => function.runtime_metadata(),
                _ => None,
            })
            .collect::<Vec<_>>();
        debug_assert!(functions.is_sorted_by_key(|f| f.function_id));
        FunctionMetadataTable { functions }
    }

    pub(crate) fn update_function_lookup(&self) {
        self.functions.retain_dynamic(|ptr| {
            let Some(new_ptr) = self.forwarded(*ptr) else {
                return false;
            };
            *ptr = new_ptr;
            true
        });
    }
}
