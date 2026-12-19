use ouroboros::self_referencing;

pub use crate::jsonish::parse;
use crate::{
    deserializer::coercer::{ParsingContext, ParsingError},
    sap_model::{NamedTy, Ty, TyResolvedRef, TypeRefDb},
};

pub mod baml_value;
pub mod deserializer;
pub mod jsonish;
pub mod sap_model;
#[cfg(test)]
mod tests;
pub mod to_baml_ty;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamingMode {
    NonStreaming,
    Streaming,
}

pub struct CompiledSapModel {
    inner: CompiledSapModelInner,
}

impl CompiledSapModel {
    pub fn from_type_ctx(
        type_ctx: sap_model::TypeCtx,
        target: sap_model::ParseTy,
    ) -> Result<Self, sap_model::ConvertError> {
        let target = type_ctx.normalize_parse_target(target);
        let type_ctx = type_ctx.analyzed(&target)?;
        type_ctx.reject_target(&target)?;
        type_ctx.reject_self_holding_shapes()?;
        let inner = CompiledSapModelInner::try_new(
            type_ctx,
            target,
            sap_model::TypeCtx::build_db,
            sap_model::TypeCtx::convert_ty,
        )?;
        Ok(Self { inner })
    }
    pub fn db(&self) -> &TypeRefDb<'_, NamedTy> {
        self.inner.borrow_db()
    }

    pub fn ty(&self) -> &Ty<'_, NamedTy> {
        self.inner.borrow_ty()
    }

    pub fn resolved_target(&self) -> Result<TyResolvedRef<'_, NamedTy>, ParsingError> {
        self.db()
            .resolve(self.ty())
            .map_err(|name| ParsingContext::new(self.db()).error_type_resolution(name))
    }
}

#[self_referencing]
struct CompiledSapModelInner {
    pub type_ctx: sap_model::TypeCtx,
    pub parse_ty: sap_model::ParseTy,
    #[borrows(type_ctx)]
    #[covariant]
    pub db: TypeRefDb<'this, NamedTy>,
    #[borrows(type_ctx, parse_ty)]
    #[covariant]
    pub ty: Ty<'this, NamedTy>,
}
