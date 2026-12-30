//! Per-function and per-let body queries.
//!
//! Reads from the `ItemTree` (full AST data) — no CST re-parsing needed.
//! The semantic body (no spans) and the source map (spans) are split into
//! separate queries for Salsa early-cutoff.

use std::sync::Arc;

use baml_compiler2_ast::{AstSourceMap, BuiltinKind, Expr, ExprBody, FunctionBodyDef};

use crate::loc::{ClassLoc, EnumLoc, FunctionLoc, LetLoc};

/// Semantic function body — either an expression body, a builtin, or missing.
///
/// No spans — those live in the companion `AstSourceMap` returned by
/// `function_body_source_map`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionBody {
    /// Expression body (semantic arena, no spans).
    Expr(ExprBody),
    /// Rust-bound builtin implementation (`rust function` or IO `rust function`).
    Builtin(BuiltinKind),
    /// Body was omitted or could not be parsed.
    Missing,
}

impl FunctionBody {
    /// Whether the body ends in a final expression, the value it evaluates
    /// to. A body that ends in a statement has none, and neither has a
    /// function with no expression body at all.
    pub fn has_final_expr(&self) -> bool {
        match self {
            FunctionBody::Expr(body) => body.root_expr.is_some_and(|root| {
                matches!(
                    body.exprs[root],
                    Expr::Block {
                        tail_expr: Some(_),
                        ..
                    }
                )
            }),
            FunctionBody::Builtin(_) | FunctionBody::Missing => false,
        }
    }
}

/// Salsa query: semantic function body (no source map).
///
/// Downstream type-checking queries depend on this and will NOT re-run on
/// whitespace-only file changes (the `ExprBody` arena is span-free).
#[salsa::tracked(returns(clone))]
pub fn function_body<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> Arc<FunctionBody> {
    let file = function.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let func_data = &item_tree[function.id(db)];

    let body = match &func_data.body {
        Some(FunctionBodyDef::Expr(expr_body, _source_map)) => {
            FunctionBody::Expr(expr_body.clone())
        }
        Some(FunctionBodyDef::Builtin(BuiltinKind::Intrinsic))
            if is_spawn(db, file, &func_data.name) =>
        {
            FunctionBody::Builtin(BuiltinKind::Spawn)
        }
        Some(FunctionBodyDef::Builtin(kind)) => FunctionBody::Builtin(*kind),
        None => FunctionBody::Missing,
    };

    Arc::new(body)
}

/// Whether the `builtin function` named `name` in `file` is
/// `baml.spawn.__spawn`, which lowers to a task boundary rather than an
/// operation in place.
fn is_spawn(db: &dyn crate::Db, file: baml_base::SourceFile, name: &baml_base::Name) -> bool {
    let package = crate::file_package::file_package(db, file);
    name.as_str() == "__spawn"
        && matches!(package.namespace_path.as_slice(), [namespace] if namespace.as_str() == "spawn")
        && crate::package::lang_roots(db).is(baml_base::LangPackage::Baml, package.root)
}

/// Salsa query: function body source map (spans only).
///
/// Re-runs on any file change, but because downstream type queries only depend
/// on `function_body`, they are unaffected by whitespace-only changes.
#[salsa::tracked(returns(clone))]
pub fn function_body_source_map<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<AstSourceMap> {
    let file = function.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let func_data = &item_tree[function.id(db)];

    match &func_data.body {
        Some(FunctionBodyDef::Expr(_body, source_map)) => Some(source_map.clone()),
        _ => None,
    }
}

/// Semantic let-binding body — the initializer expression, or missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LetBody {
    /// Expression initializer (semantic arena, no spans).
    Expr(ExprBody),
    /// Initializer was omitted or could not be parsed.
    Missing,
}

/// Salsa query: semantic let-binding body (no source map).
///
/// Downstream type-checking queries depend on this and will NOT re-run on
/// whitespace-only file changes (the `ExprBody` arena is span-free).
#[salsa::tracked(returns(clone))]
pub fn let_body<'db>(db: &'db dyn crate::Db, let_binding: LetLoc<'db>) -> Arc<LetBody> {
    let file = let_binding.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let let_data = &item_tree[let_binding.id(db)];

    let body = match &let_data.initializer {
        Some((expr_body, _source_map)) => LetBody::Expr(expr_body.clone()),
        None => LetBody::Missing,
    };

    Arc::new(body)
}

/// Salsa query: let-binding body source map (spans only).
///
/// Re-runs on any file change, but because downstream type queries only depend
/// on `let_body`, they are unaffected by whitespace-only changes.
#[salsa::tracked(returns(clone))]
pub fn let_body_source_map<'db>(
    db: &'db dyn crate::Db,
    let_binding: LetLoc<'db>,
) -> Option<AstSourceMap> {
    let file = let_binding.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let let_data = &item_tree[let_binding.id(db)];

    let_data
        .initializer
        .as_ref()
        .map(|(_body, source_map)| source_map.clone())
}

/// A definition that owns an expression body - the key type for body queries
/// and (in `baml_compiler2_hir_ty`) inference, mirroring rust-analyzer's
/// `DefWithBodyId`.
///
/// Lambdas are deliberately not members: a lambda's body lives in its owner's
/// arena and is typed by the owner's inference pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum BodyOwnerId<'db> {
    Function(FunctionLoc<'db>),
    Let(LetLoc<'db>),
    /// A function's parameter-default expressions - ONE owner per
    /// function because all its defaults share one arena
    /// (`FunctionDefaults.exprs`). Small expression contexts as ordinary
    /// body owners is rust-analyzer's shape (`DefWithBodyId::VariantId`
    /// for enum discriminants, `AnonConstId` in the new solver).
    ParameterDefaults(FunctionLoc<'db>),
    /// A class's and its fields' typed tag argument expressions, sharing one
    /// arena (`ClassTags.exprs`).
    ClassTags(ClassLoc<'db>),
    /// An enum's and its variants' typed tag argument expressions, sharing one
    /// arena (`EnumTags.exprs`).
    EnumTags(EnumLoc<'db>),
    /// A function's typed tag argument expressions (`FunctionTags.exprs`).
    FunctionTags(FunctionLoc<'db>),
}

impl<'db> BodyOwnerId<'db> {
    pub fn file(self, db: &'db dyn crate::Db) -> baml_base::SourceFile {
        match self {
            BodyOwnerId::Function(function) => function.file(db),
            BodyOwnerId::Let(let_binding) => let_binding.file(db),
            BodyOwnerId::ParameterDefaults(function) => function.file(db),
            BodyOwnerId::ClassTags(class) => class.file(db),
            BodyOwnerId::EnumTags(enm) => enm.file(db),
            BodyOwnerId::FunctionTags(function) => function.file(db),
        }
    }

    /// Whether this owner is the `@` tag arguments of a declaration.
    pub fn is_tags(self) -> bool {
        matches!(
            self,
            BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) | BodyOwnerId::FunctionTags(_)
        )
    }
}

impl<'db> From<FunctionLoc<'db>> for BodyOwnerId<'db> {
    fn from(function: FunctionLoc<'db>) -> BodyOwnerId<'db> {
        BodyOwnerId::Function(function)
    }
}

impl<'db> From<LetLoc<'db>> for BodyOwnerId<'db> {
    fn from(let_binding: LetLoc<'db>) -> BodyOwnerId<'db> {
        BodyOwnerId::Let(let_binding)
    }
}

/// A body owner's body, borrowing the per-kind query results without cloning
/// the arenas out of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerBody {
    Function(Arc<FunctionBody>),
    Let(Arc<LetBody>),
    ParameterDefaults(Arc<crate::signature::FunctionParameterDefaults>),
    ClassTags(Arc<crate::item_data::ClassTags>),
    EnumTags(Arc<crate::item_data::EnumTags>),
    FunctionTags(Arc<crate::item_data::FunctionTags>),
}

impl OwnerBody {
    /// The expression body, if the owner has one (`None` for builtin and
    /// missing bodies).
    pub fn expr_body(&self) -> Option<&ExprBody> {
        match self {
            OwnerBody::Function(body) => match body.as_ref() {
                FunctionBody::Expr(expr_body) => Some(expr_body),
                FunctionBody::Builtin(_) | FunctionBody::Missing => None,
            },
            OwnerBody::Let(body) => match body.as_ref() {
                LetBody::Expr(expr_body) => Some(expr_body),
                LetBody::Missing => None,
            },
            OwnerBody::ParameterDefaults(defaults) => Some(&defaults.defaults.exprs),
            OwnerBody::ClassTags(tags) => Some(&tags.exprs.exprs),
            OwnerBody::EnumTags(tags) => Some(&tags.exprs.exprs),
            OwnerBody::FunctionTags(tags) => Some(&tags.exprs.exprs),
        }
    }
}

/// The body of any body owner (rust-analyzer's `DefWithBodyId` pattern).
pub fn body<'db>(db: &'db dyn crate::Db, owner: BodyOwnerId<'db>) -> OwnerBody {
    match owner {
        BodyOwnerId::Function(function) => OwnerBody::Function(function_body(db, function)),
        BodyOwnerId::Let(let_binding) => OwnerBody::Let(let_body(db, let_binding)),
        BodyOwnerId::ParameterDefaults(function) => OwnerBody::ParameterDefaults(
            crate::signature::function_parameter_defaults(db, function),
        ),
        BodyOwnerId::ClassTags(class) => {
            OwnerBody::ClassTags(crate::item_data::class_tags(db, class))
        }
        BodyOwnerId::EnumTags(enm) => OwnerBody::EnumTags(crate::item_data::enum_tags(db, enm)),
        BodyOwnerId::FunctionTags(function) => {
            OwnerBody::FunctionTags(crate::item_data::function_tags(db, function))
        }
    }
}

/// The body source map of any body owner (spans only).
pub fn body_source_map<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
) -> Option<baml_compiler2_ast::AstSourceMap> {
    match owner {
        BodyOwnerId::Function(function) => function_body_source_map(db, function),
        BodyOwnerId::Let(let_binding) => let_body_source_map(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => Some(
            crate::signature::function_parameter_defaults(db, function)
                .defaults
                .source_map
                .clone(),
        ),
        BodyOwnerId::ClassTags(class) => Some(
            crate::item_data::class_tags(db, class)
                .exprs
                .source_map
                .clone(),
        ),
        BodyOwnerId::EnumTags(enm) => Some(
            crate::item_data::enum_tags(db, enm)
                .exprs
                .source_map
                .clone(),
        ),
        BodyOwnerId::FunctionTags(function) => Some(
            crate::item_data::function_tags(db, function)
                .exprs
                .source_map
                .clone(),
        ),
    }
}

/// The scope opened for a body owner's body.
pub fn body_scope<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
) -> Option<crate::scope::ScopeId<'db>> {
    match owner {
        BodyOwnerId::Function(function) => crate::item_data::function_scope(db, function),
        BodyOwnerId::Let(let_binding) => crate::item_data::let_scope(db, let_binding),
        // Defaults are keyed under the FUNCTION's scope (the semantic
        // index walks them there, `ExprMetadataScope::ParameterDefault`).
        BodyOwnerId::ParameterDefaults(function) => crate::item_data::function_scope(db, function),
        // Tag arguments are keyed under the CLASS/ENUM's scope
        // (`ExprMetadataScope::TagArg`).
        BodyOwnerId::ClassTags(class) => crate::item_data::class_scope(db, class),
        BodyOwnerId::EnumTags(enm) => crate::item_data::enum_scope(db, enm),
        BodyOwnerId::FunctionTags(function) => crate::item_data::function_tags_scope(db, function),
    }
}

/// Every body owner in `file`: functions (methods included), then top-level
/// lets, each group in source order.
pub fn file_body_owners(db: &dyn crate::Db, file: baml_base::SourceFile) -> Vec<BodyOwnerId<'_>> {
    let functions = crate::item_data::file_functions(db, file)
        .iter()
        .copied()
        .map(Into::into);
    let lets = crate::item_data::file_lets(db, file)
        .iter()
        .copied()
        .map(Into::into);
    functions.chain(lets).collect()
}
