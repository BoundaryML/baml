//! MIR lowers from the body's and parameter defaults' checked `hir_ty`
//! inference results, one per arena.

use baml_compiler2_hir::{
    body::BodyOwnerId,
    loc::{FunctionLoc, LetLoc},
};
use baml_compiler2_hir_ty::infer::{self, checked_body};
pub(crate) use baml_compiler2_hir_ty::infer::{
    ParamBinding, PathBase, Receiver, ScopedTypeBinding,
};

use crate::ir::{DeclRuntimeTy, MirInternalError};

/// A checked inference result: lowering reads no other kind.
pub(crate) type InferenceResult<'db> = infer::CheckedInferenceResult<'db>;
pub(crate) type MemberResolution<'db> = infer::MemberResolution<'db, DeclRuntimeTy>;
pub(crate) type MethodCallee<'db> = infer::MethodCallee<'db, DeclRuntimeTy>;
pub(crate) type ResolvedPath<'db> = infer::ResolvedPath<'db, DeclRuntimeTy>;
pub(crate) type CallPlan = infer::CallPlan<DeclRuntimeTy>;

/// The inference results behind the `tir_*` accessors, one per arena.
pub(crate) struct InferenceTables<'db> {
    body: &'db InferenceResult<'db>,
    /// A function's parameter defaults; a `let` has no parameters.
    defaults: Option<&'db InferenceResult<'db>>,
}

impl<'db> InferenceTables<'db> {
    /// The checked results of a function's body and parameter defaults.
    /// Lowering runs only for a world that checked clean
    /// (`baml_db::CheckedWorld`), so an owner with none is an internal
    /// inconsistency.
    pub(crate) fn for_function(
        db: &'db dyn crate::Db,
        function: FunctionLoc<'db>,
    ) -> Result<Self, MirInternalError> {
        let owner = || {
            format!(
                "`{}` in {}",
                baml_compiler2_hir::item_data::function_data(db, function).name,
                function.file(db).path(db)
            )
        };
        #[cfg(debug_assertions)]
        assert_signature_checked(db, function, &owner);
        Ok(InferenceTables {
            body: checked(db, BodyOwnerId::Function(function), &owner)?,
            defaults: Some(checked(
                db,
                BodyOwnerId::ParameterDefaults(function),
                &owner,
            )?),
        })
    }

    /// The checked result of a `let` initializer; see [`Self::for_function`].
    pub(crate) fn for_let(
        db: &'db dyn crate::Db,
        let_binding: LetLoc<'db>,
    ) -> Result<Self, MirInternalError> {
        let owner = || {
            format!(
                "`let {}` in {}",
                baml_compiler2_hir::item_data::let_data(db, let_binding).name,
                let_binding.file(db).path(db)
            )
        };
        Ok(InferenceTables {
            body: checked(db, BodyOwnerId::Let(let_binding), &owner)?,
            defaults: None,
        })
    }

    /// The checked result of a class, enum, or function's typed-tag argument arena.
    pub(crate) fn for_tag_owner(
        db: &'db dyn crate::Db,
        tag_owner: BodyOwnerId<'db>,
    ) -> Result<Self, MirInternalError> {
        let owner = || match tag_owner {
            BodyOwnerId::ClassTags(class) => format!(
                "tags on `class {}` in {}",
                baml_compiler2_hir::item_data::class_data(db, class).name,
                class.file(db).path(db)
            ),
            BodyOwnerId::EnumTags(enm) => format!(
                "tags on `enum {}` in {}",
                baml_compiler2_hir::item_data::enum_data(db, enm).name,
                enm.file(db).path(db)
            ),
            BodyOwnerId::FunctionTags(function) => format!(
                "tags on `function {}` in {}",
                baml_compiler2_hir::item_data::function_data(db, function).name,
                function.file(db).path(db)
            ),
            _ => unreachable!("for_tag_owner only accepts a declaration's tags"),
        };
        Ok(InferenceTables {
            body: checked(db, tag_owner, &owner)?,
            defaults: None,
        })
    }

    /// The body's results.
    pub(crate) fn body(&self) -> &'db InferenceResult<'db> {
        self.body
    }

    /// The parameter defaults' results; `None` for a `let`.
    pub(crate) fn parameter_defaults(&self) -> Option<&'db InferenceResult<'db>> {
        self.defaults
    }
}

fn checked<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
    describe: &dyn Fn() -> String,
) -> Result<&'db InferenceResult<'db>, MirInternalError> {
    checked_body(db, owner).map_err(|unchecked| MirInternalError {
        message: format!("{unchecked}: {}", describe()),
        span: None,
    })
}

/// The debug probe of a function's typed signature: like its body, it
/// carries no error sentinel in a world that checked clean.
#[cfg(debug_assertions)]
fn assert_signature_checked(
    db: &dyn crate::Db,
    function: FunctionLoc<'_>,
    owner: &dyn Fn() -> String,
) {
    // The throws checked is the one emit consumes (`callable_throws`, which
    // for a closed clause IS the signature's).
    let signature = baml_compiler2_hir_ty::lower::function_signature(db, function);
    let throws = baml_compiler2_hir_ty::callable::callable_throws(db, function).0;
    let erroneous = signature
        .params
        .iter()
        .find(|param| baml_type::contains_error(&param.ty))
        .map(|param| format!("parameter `{}`: {:?}", param.name, param.ty))
        .or_else(|| {
            baml_type::contains_error(&signature.ret)
                .then(|| format!("return type {:?}", signature.ret))
        })
        .or_else(|| baml_type::contains_error(&throws).then(|| format!("throws {throws:?}")));
    if let Some(part) = erroneous {
        panic!(
            "the error sentinel survived to code generation in the signature of {}: {part}",
            owner()
        );
    }
}
