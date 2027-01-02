use baml_compiler2_hir::{
    body::BodyOwnerId,
    loc::{FunctionLoc, LetLoc},
};
use baml_compiler2_hir_ty::infer::{self, checked_body, infer_body};
pub(crate) use baml_compiler2_hir_ty::infer::{
    ParamBinding, PathBase, Receiver, ScopedTypeBinding,
};

use crate::ir::{DeclRuntimeTy, MirInternalError};

pub(crate) type InferenceResult<'db> = infer::CheckedInferenceResult<'db>;
pub(crate) type MemberResolution<'db> = infer::MemberResolution<'db, DeclRuntimeTy>;
pub(crate) type MethodCallee<'db> = infer::MethodCallee<'db, DeclRuntimeTy>;
pub(crate) type ResolvedPath<'db> = infer::ResolvedPath<'db, DeclRuntimeTy>;
pub(crate) type CallPlan = infer::CallPlan<DeclRuntimeTy>;

pub(crate) enum InferenceRef<'db> {
    Borrowed(&'db InferenceResult<'db>),
    Owned(Box<InferenceResult<'db>>),
}

impl<'db> InferenceRef<'db> {
    pub(crate) fn as_ref(&self) -> &InferenceResult<'db> {
        match self {
            Self::Borrowed(r) => r,
            Self::Owned(b) => b,
        }
    }
}

pub(crate) struct InferenceTables<'db> {
    body: InferenceRef<'db>,
    defaults: Option<InferenceRef<'db>>,
}

impl<'db> InferenceTables<'db> {
    pub(crate) fn for_function(
        db: &'db dyn baml_compiler2_hir::Db,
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
        let body = checked(db, BodyOwnerId::Function(function), &owner)?;
        let defaults = checked(db, BodyOwnerId::ParameterDefaults(function), &owner)?;
        Ok(InferenceTables {
            body: InferenceRef::Borrowed(body),
            defaults: Some(InferenceRef::Borrowed(defaults)),
        })
    }

    pub(crate) fn for_let(
        db: &'db dyn baml_compiler2_hir::Db,
        let_binding: LetLoc<'db>,
    ) -> Result<Self, MirInternalError> {
        let owner = || {
            format!(
                "`let {}` in {}",
                baml_compiler2_hir::item_data::let_data(db, let_binding).name,
                let_binding.file(db).path(db)
            )
        };
        let body = checked(db, BodyOwnerId::Let(let_binding), &owner)?;
        Ok(InferenceTables {
            body: InferenceRef::Borrowed(body),
            defaults: None,
        })
    }

    /// The checked result of a class, enum, or function's typed-tag argument arena.
    pub(crate) fn for_tag_owner(
        db: &'db dyn baml_compiler2_hir::Db,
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
        let body = checked(db, tag_owner, &owner)?;
        Ok(InferenceTables {
            body: InferenceRef::Borrowed(body),
            defaults: None,
        })
    }

    /// Lenient inference tables for pure borrow checking (`check_body_borrows`):
    /// uses `checked_body` when clean (zero copy), or falls back to `infer_body`
    /// with `Error` types mapped to `DeclRuntimeTy::Unknown` so borrow checking
    /// still runs cleanly on files with type errors without panicking.
    pub(crate) fn for_borrow_check(
        db: &'db dyn baml_compiler2_hir::Db,
        owner: BodyOwnerId<'db>,
    ) -> Self {
        let body = lenient_infer(db, owner);
        let defaults = match owner {
            BodyOwnerId::Function(func) => {
                Some(lenient_infer(db, BodyOwnerId::ParameterDefaults(func)))
            }
            _ => None,
        };
        InferenceTables { body, defaults }
    }

    pub(crate) fn body(&self) -> &InferenceResult<'db> {
        self.body.as_ref()
    }

    pub(crate) fn parameter_defaults(&self) -> Option<&InferenceResult<'db>> {
        self.defaults.as_ref().map(InferenceRef::as_ref)
    }
}

fn lenient_infer<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> InferenceRef<'db> {
    if let Ok(checked) = checked_body(db, owner) {
        return InferenceRef::Borrowed(checked);
    }
    let raw = infer_body(db, owner);
    let mapped = raw
        .clone()
        .try_map_types(|ty| {
            Ok::<_, std::convert::Infallible>(
                baml_type::RuntimeTy::try_from(ty).unwrap_or(DeclRuntimeTy::Unknown),
            )
        })
        .unwrap_or_else(|e| match e {});
    InferenceRef::Owned(Box::new(mapped))
}

fn checked<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    describe: &dyn Fn() -> String,
) -> Result<&'db InferenceResult<'db>, MirInternalError> {
    checked_body(db, owner).map_err(|unchecked| MirInternalError {
        message: format!("{unchecked}: {}", describe()),
        span: None,
    })
}

#[cfg(debug_assertions)]
fn assert_signature_checked(
    db: &dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'_>,
    owner: &dyn Fn() -> String,
) {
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
