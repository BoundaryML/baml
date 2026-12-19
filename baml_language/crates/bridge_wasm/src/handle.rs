use bridge_ctypes::{HANDLE_TABLE, TableKey, WireHandle, baml_bridge::cffi::BamlHandleType};
use js_sys::{Object, Reflect};
use wasm_bindgen::prelude::*;

fn type_name(ht: BamlHandleType) -> &'static str {
    match ht {
        BamlHandleType::HandleUnspecified => "unspecified",
        BamlHandleType::UntaggedBexHeap => "bex_heap",
        BamlHandleType::FunctionRef => "function_ref",
        BamlHandleType::AdtMediaImage => "image",
        BamlHandleType::AdtMediaAudio => "audio",
        BamlHandleType::AdtMediaVideo => "video",
        BamlHandleType::AdtMediaPdf => "pdf",
        BamlHandleType::AdtPromptAst => "prompt_ast",
        BamlHandleType::AdtTaggedHeapHandle => "tagged_heap_handle",
        BamlHandleType::AdtFunctionSpec => "function_spec",
        BamlHandleType::AdtRuntimeValue => "runtime_value",
        BamlHandleType::HostValueCallable => "host_value_callable",
        BamlHandleType::HostValueOpaque => "host_value_opaque",
        BamlHandleType::InvocationState => "invocation_state",
        BamlHandleType::TraceReservation => "trace_reservation",
        BamlHandleType::HostValuePin => "host_value_pin",
    }
}

#[wasm_bindgen]
pub struct BamlHandle {
    key: u64,
    handle_type: BamlHandleType,
}

#[wasm_bindgen]
impl BamlHandle {
    #[wasm_bindgen(constructor)]
    pub fn new(key: &str, handle_type: i32) -> BamlHandle {
        let key = key.parse().unwrap_or(0);
        BamlHandle {
            key,
            handle_type: BamlHandleType::try_from(handle_type)
                .unwrap_or(BamlHandleType::HandleUnspecified),
        }
    }

    #[wasm_bindgen(js_name = "cloneHandle")]
    pub fn clone_handle(&self) -> Result<BamlHandle, JsError> {
        let new_key = TableKey::new(self.key)
            .and_then(|key| HANDLE_TABLE.clone_handle(key))
            .ok_or_else(|| JsError::new("Handle is no longer valid"))?;
        Ok(BamlHandle {
            key: new_key.get(),
            handle_type: self.handle_type,
        })
    }

    #[wasm_bindgen(getter, js_name = "handleType")]
    pub fn handle_type_i32(&self) -> i32 {
        self.handle_type as i32
    }

    #[wasm_bindgen(getter)]
    pub fn key(&self) -> String {
        self.key.to_string()
    }

    #[allow(clippy::doc_markdown)]
    #[wasm_bindgen(getter, js_name = "typeName")]
    pub fn type_name_str(&self) -> String {
        type_name(self.handle_type).to_owned()
    }

    #[wasm_bindgen(js_name = "toJSON")]
    pub fn to_json(&self) -> JsValue {
        let obj = Object::new();
        let _ = Reflect::set(
            &obj,
            &"key".into(),
            &JsValue::from_str(&self.key.to_string()),
        );
        let _ = Reflect::set(
            &obj,
            &"handle_type".into(),
            &JsValue::from_str(type_name(self.handle_type)),
        );
        obj.into()
    }
}

impl Drop for BamlHandle {
    fn drop(&mut self) {
        if let Ok(WireHandle::Engine(key)) =
            WireHandle::from_parts(self.key, self.handle_type as i32)
        {
            let _ = HANDLE_TABLE.release(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_handle_type_names_are_stable() {
        assert_eq!(type_name(BamlHandleType::AdtFunctionSpec), "function_spec");
        assert_eq!(type_name(BamlHandleType::AdtRuntimeValue), "runtime_value");
    }
}
