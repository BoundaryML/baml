//! Per-function signature queries.
//!
//! These carry the written `TypeExpr`s and default expressions. Type checking
//! reads the span-free [`function_data`](crate::item_data::function_data).

use std::sync::Arc;

use baml_base::Name;
use baml_compiler2_ast::{DefaultExprId, FunctionDefaults, TypeExpr, TypeExprKind};
use text_size::TextRange;

use crate::loc::FunctionLoc;

/// A function's signature as written: param names and unresolved types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSignature {
    pub name: baml_base::Name,
    /// Parameter names paired with their unresolved type expressions.
    pub params: Vec<SignatureParam>,
    /// Return type (None if omitted).
    pub return_type: Option<SignatureTypeExpr>,
    /// Declared throws contract type (None if omitted).
    pub throws: Option<SignatureTypeExpr>,
}

/// A signature's written type, compared **including its spans**.
///
/// The signature queries are memoized, and consumers lower these types with a
/// diagnostic sink that anchors on the spans inside them. [`TypeExpr`]'s own
/// `PartialEq` ignores spans, so without this wrapper a signature whose types
/// had merely *moved* would compare equal, consumers would not re-run, and
/// their diagnostics would point at stale ranges.
///
/// Comparing spans costs this query its early cutoff across a whitespace edit:
/// a consumer that reads spans has to re-run when they move.
#[derive(Debug, Clone, Eq)]
pub struct SignatureTypeExpr(TypeExpr);

impl PartialEq for SignatureTypeExpr {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.0.spans() == other.0.spans()
    }
}

impl std::ops::Deref for SignatureTypeExpr {
    type Target = TypeExpr;

    fn deref(&self) -> &TypeExpr {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureParam {
    pub name: Name,
    pub ty: SignatureTypeExpr,
    pub has_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParameterDefaults {
    /// One default-expression reference per parameter, parallel to
    /// `FunctionSignature::params`.
    pub params: Vec<Option<DefaultExprId>>,
    /// The definition-local default expression arena and source map.
    pub defaults: FunctionDefaults,
}

impl FunctionParameterDefaults {
    pub fn param_default(&self, index: usize) -> Option<DefaultExprId> {
        self.params.get(index).copied().flatten()
    }
}

/// The signature as written, its types keeping their spans (see
/// [`SignatureTypeExpr`]), so it does not cut off when they move; span-free
/// consumers use [`crate::item_data::function_data`].
#[salsa::tracked(returns(clone))]
pub fn function_signature<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Arc<FunctionSignature> {
    let data = function.def(db);
    Arc::new(FunctionSignature {
        name: data.name.clone(),
        params: data
            .params
            .iter()
            .map(|param| SignatureParam {
                name: param.name.clone(),
                ty: SignatureTypeExpr(
                    param
                        .type_expr
                        .clone()
                        .unwrap_or_else(|| TypeExprKind::Missing.at(TextRange::default())),
                ),
                has_default: param.default.is_some(),
            })
            .collect(),
        return_type: data.return_type.clone().map(SignatureTypeExpr),
        throws: data.throws.clone().map(SignatureTypeExpr),
    })
}

/// A function's default expressions. Kept apart from its signature so that
/// changing one does not invalidate consumers that only need callable shape or
/// optionality.
#[salsa::tracked(returns(ref))]
pub fn function_parameter_defaults<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> FunctionParameterDefaults {
    let data = function.def(db);
    FunctionParameterDefaults {
        params: data.params.iter().map(|param| param.default).collect(),
        defaults: data.defaults.clone(),
    }
}
