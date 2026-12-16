#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::sap::_ParseCache {
        type Marker = crate::bindings::sap::_ParseCache::Instance;
    }
}

use crate::bindings::{
    Any, AsyncCx, AsyncGcThrow, AsyncRoot, AsyncType, Gc, GcThrow, Panic, Root, Str, Type,
    errors::{LlmClient, ParseError},
};

const SAP_UNSUPPORTED_MSG: &str = "baml.sap is not yet supported in native Cranelift builds";

pub struct Natives;

pub mod sap {
    pub struct _ParseCache;
}

impl crate::bindings::sap::Rust for Natives {
    fn _new_parse_cache<'s>(
        gc: &mut Gc<'s>,
        _type_param_0_t: Type<'s>,
    ) -> Result<
        Root<'s, crate::bindings::sap::_ParseCache::Instance>,
        GcThrow<'s, Root<'s, ParseError::Instance>>,
    > {
        Err(GcThrow::Error(gc.alloc_owned(ParseError::Owned {
            message: SAP_UNSUPPORTED_MSG.to_owned(),
        })))
    }

    fn _reads_shapes<'s>(_gc: &mut Gc<'s>, _type_param_0_t: Type<'s>) -> Result<bool, Panic<'s>> {
        Ok(false)
    }

    async fn coerce<'s>(
        cx: &mut AsyncCx<'s>,
        _type_param_0_t: AsyncType<'s>,
        _value: AsyncRoot<'s, Any>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, ParseError::Instance>>> {
        Err(AsyncGcThrow::Error(cx.with_gc(|gc| {
            gc.alloc_async(ParseError::Owned {
                message: SAP_UNSUPPORTED_MSG.to_owned(),
            })
        })))
    }
}

impl crate::bindings::sap::_ParseCache::Rust for crate::sap::_ParseCache {
    async fn _parse_final<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        _type_param_0_t: AsyncType<'s>,
        _json: AsyncRoot<'s, Str>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, LlmClient::Instance>>> {
        Err(AsyncGcThrow::Error(cx.with_gc(|gc| {
            gc.alloc_async(LlmClient::Owned {
                message: SAP_UNSUPPORTED_MSG.to_owned(),
            })
        })))
    }

    async fn _parse_partial<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        _type_param_0_t: AsyncType<'s>,
        _json: AsyncRoot<'s, Str>,
    ) -> Result<AsyncRoot<'s, Any>, AsyncGcThrow<'s, AsyncRoot<'s, LlmClient::Instance>>> {
        Err(AsyncGcThrow::Error(cx.with_gc(|gc| {
            gc.alloc_async(LlmClient::Owned {
                message: SAP_UNSUPPORTED_MSG.to_owned(),
            })
        })))
    }
}
