//! Body queries. The semantic body and its spans are separate queries, so that
//! consumers of the first survive an edit that only moves the second.

use baml_compiler2_ast::{AstSourceMap, BuiltinKind, Expr, ExprBody, FunctionBodyDef};

use crate::{
    item_data::ScopeOwner,
    loc::{ClassLoc, EnumLoc, FunctionLoc, LetLoc},
};

/// Semantic function body — either an expression body, a builtin, or missing.
///
/// No spans: those are [`function_body_source_map`]'s.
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
#[salsa::tracked(returns(ref))]
pub fn function_body<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> FunctionBody {
    let def = function.def(db);
    match &def.body {
        Some(FunctionBodyDef::Expr(expr_body, _source_map)) => {
            FunctionBody::Expr(expr_body.clone())
        }
        Some(FunctionBodyDef::Builtin(BuiltinKind::Intrinsic))
            if is_spawn(db, function.file(db), &def.name) =>
        {
            FunctionBody::Builtin(BuiltinKind::Spawn)
        }
        Some(FunctionBodyDef::Builtin(kind)) => FunctionBody::Builtin(*kind),
        None => FunctionBody::Missing,
    }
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

/// The spans of [`function_body`].
#[salsa::tracked(returns(as_ref))]
pub fn function_body_source_map<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<AstSourceMap> {
    match &function.def(db).body {
        Some(FunctionBodyDef::Expr(_body, source_map)) => Some(source_map.clone()),
        _ => None,
    }
}

/// Salsa query: the initializer expression of a let binding (no source map),
/// `None` if it was omitted or could not be parsed.
///
/// Downstream type-checking queries depend on this and will NOT re-run on
/// whitespace-only file changes (the `ExprBody` arena is span-free).
#[salsa::tracked(returns(as_ref))]
pub fn let_body<'db>(db: &'db dyn crate::Db, let_binding: LetLoc<'db>) -> Option<ExprBody> {
    let (expr_body, _source_map) = let_binding.def(db).initializer.as_ref()?;
    Some(expr_body.clone())
}

/// The spans of [`let_body`].
#[salsa::tracked(returns(as_ref))]
pub fn let_body_source_map<'db>(
    db: &'db dyn crate::Db,
    let_binding: LetLoc<'db>,
) -> Option<AstSourceMap> {
    let (_body, source_map) = let_binding.def(db).initializer.as_ref()?;
    Some(source_map.clone())
}

/// A definition that owns an expression body - the key type for body queries
/// and (in `baml_compiler2_hir_ty`) inference.
///
/// Lambdas are deliberately not members: a lambda's body lives in its owner's
/// arena and is typed by the owner's inference pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum BodyOwnerId<'db> {
    Function(FunctionLoc<'db>),
    Let(LetLoc<'db>),
    /// A function's parameter-default expressions - ONE owner per
    /// function because all its defaults share one arena
    /// (`FunctionDefaults.exprs`).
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
    /// The item the body is part of.
    fn item(self) -> ScopeOwner<'db> {
        match self {
            BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
                function.into()
            }
            BodyOwnerId::Let(let_binding) => let_binding.into(),
            BodyOwnerId::ClassTags(class) => class.into(),
            BodyOwnerId::EnumTags(enm) => enm.into(),
            BodyOwnerId::FunctionTags(function) => ScopeOwner::FunctionTags(function),
        }
    }

    pub fn file(self, db: &'db dyn crate::Db) -> baml_base::SourceFile {
        self.item().file(db)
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

/// The expression body of any body owner; `None` for a builtin or missing one.
pub fn body<'db>(db: &'db dyn crate::Db, owner: BodyOwnerId<'db>) -> Option<&'db ExprBody> {
    match owner {
        BodyOwnerId::Function(function) => match function_body(db, function) {
            FunctionBody::Expr(expr_body) => Some(expr_body),
            FunctionBody::Builtin(_) | FunctionBody::Missing => None,
        },
        BodyOwnerId::Let(let_binding) => let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => Some(
            &crate::signature::function_parameter_defaults(db, function)
                .defaults
                .exprs,
        ),
        BodyOwnerId::ClassTags(class) => Some(&crate::item_data::class_tags(db, class).exprs.exprs),
        BodyOwnerId::EnumTags(enm) => Some(&crate::item_data::enum_tags(db, enm).exprs.exprs),
        BodyOwnerId::FunctionTags(function) => {
            Some(&crate::item_data::function_tags(db, function).exprs.exprs)
        }
    }
}

/// The body source map of any body owner (spans only).
pub fn body_source_map<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
) -> Option<&'db AstSourceMap> {
    match owner {
        BodyOwnerId::Function(function) => function_body_source_map(db, function),
        BodyOwnerId::Let(let_binding) => let_body_source_map(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => Some(
            &crate::signature::function_parameter_defaults(db, function)
                .defaults
                .source_map,
        ),
        BodyOwnerId::ClassTags(class) => {
            Some(&crate::item_data::class_tags(db, class).exprs.source_map)
        }
        BodyOwnerId::EnumTags(enm) => Some(&crate::item_data::enum_tags(db, enm).exprs.source_map),
        BodyOwnerId::FunctionTags(function) => Some(
            &crate::item_data::function_tags(db, function)
                .exprs
                .source_map,
        ),
    }
}

/// The scope a body is walked in: its item's, also for parameter defaults and
/// the tag arguments of a class or enum. A function's have their own.
pub fn body_scope<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
) -> Option<crate::scope::ScopeId<'db>> {
    crate::item_data::item_scope(db, owner.item())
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

/// Everything in `file` that is inferred as a body: each function followed by
/// its parameter defaults, then top-level lets, then the tag arguments of
/// classes, enums and functions, each group in source order.
pub fn file_inferred_owners(
    db: &dyn crate::Db,
    file: baml_base::SourceFile,
) -> Vec<BodyOwnerId<'_>> {
    use crate::item_data::{
        file_classes, file_enums, file_functions, file_lets, file_tagged_functions,
    };
    let functions = file_functions(db, file).iter().flat_map(|&function| {
        [
            BodyOwnerId::Function(function),
            BodyOwnerId::ParameterDefaults(function),
        ]
    });
    let lets = file_lets(db, file).iter().copied().map(BodyOwnerId::Let);
    let classes = file_classes(db, file)
        .iter()
        .copied()
        .map(BodyOwnerId::ClassTags);
    let enums = file_enums(db, file)
        .iter()
        .copied()
        .map(BodyOwnerId::EnumTags);
    let tagged = file_tagged_functions(db, file)
        .iter()
        .copied()
        .map(BodyOwnerId::FunctionTags);
    functions
        .chain(lets)
        .chain(classes)
        .chain(enums)
        .chain(tagged)
        .collect()
}
