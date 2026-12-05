#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
mod glue;

use crate::bindings::{
    Any, AsyncScope, GcThrow, Panic, Root, Scope, Str, Type,
    errors::{LlmClient, ParseError},
};

const SAP_UNSUPPORTED_MSG: &str = "baml.sap is not yet supported in native Cranelift builds";

pub struct Natives;

pub mod sap {
    pub struct _ParseCache;
}

impl crate::bindings::sap::Rust for Natives {
    fn _new_parse_cache<'s>(
        cx: &mut Scope<'s>,
        _type_param_0_t: Type<'s>,
    ) -> Result<
        Root<'s, crate::bindings::sap::_ParseCache::Instance>,
        GcThrow<'s, Root<'s, ParseError::Instance>>,
    > {
        Err(GcThrow::Error(cx.root_owned(ParseError::Owned {
            message: SAP_UNSUPPORTED_MSG.to_owned(),
        })))
    }

    fn _reads_shapes<'s>(
        _cx: &mut Scope<'s>,
        _type_param_0_t: Type<'s>,
    ) -> Result<bool, Panic<'s>> {
        Ok(false)
    }

    fn coerce<'s>(
        cx: &mut AsyncScope<'s>,
        _type_param_0_t: Type<'s>,
        _value: Root<'s, Any>,
    ) -> impl std::future::Future<
        Output = Result<Root<'s, Any>, GcThrow<'s, Root<'s, ParseError::Instance>>>,
    > + Send {
        std::future::ready(Err(GcThrow::Error(cx.root_owned(ParseError::Owned {
            message: SAP_UNSUPPORTED_MSG.to_owned(),
        }))))
    }
}

impl crate::bindings::sap::_ParseCache::Rust for crate::sap::_ParseCache {
    fn _parse_final<'s>(
        &self,
        cx: &mut AsyncScope<'s>,
        _type_param_0_t: Type<'s>,
        _json: Root<'s, Str>,
    ) -> impl std::future::Future<
        Output = Result<Root<'s, Any>, GcThrow<'s, Root<'s, LlmClient::Instance>>>,
    > + Send {
        std::future::ready(Err(GcThrow::Error(cx.root_owned(LlmClient::Owned {
            message: SAP_UNSUPPORTED_MSG.to_owned(),
        }))))
    }

    fn _parse_partial<'s>(
        &self,
        cx: &mut AsyncScope<'s>,
        _type_param_0_t: Type<'s>,
        _json: Root<'s, Str>,
    ) -> impl std::future::Future<
        Output = Result<Root<'s, Any>, GcThrow<'s, Root<'s, LlmClient::Instance>>>,
    > + Send {
        std::future::ready(Err(GcThrow::Error(cx.root_owned(LlmClient::Owned {
            message: SAP_UNSUPPORTED_MSG.to_owned(),
        }))))
    }
}
