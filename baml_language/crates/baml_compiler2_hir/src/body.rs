use std::sync::Arc;

use baml_compiler2_ast::{AstSourceMap, BuiltinKind, Expr, ExprBody, FunctionBodyDef};

use crate::loc::{FunctionLoc, LetLoc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionBody {
    Expr(ExprBody),
    Builtin(BuiltinKind),
    Missing,
}

impl FunctionBody {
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

fn is_spawn(db: &dyn crate::Db, file: baml_base::SourceFile, name: &baml_base::Name) -> bool {
    let package = crate::file_package::file_package(db, file);
    name.as_str() == "__spawn"
        && matches!(package.namespace_path.as_slice(), [namespace] if namespace.as_str() == "spawn")
        && crate::package::lang_roots(db).is(baml_base::LangPackage::Baml, package.root)
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LetBody {
    Expr(ExprBody),
    Missing,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum BodyOwnerId<'db> {
    Function(FunctionLoc<'db>),
    Let(LetLoc<'db>),
    ParameterDefaults(FunctionLoc<'db>),
}

impl<'db> BodyOwnerId<'db> {
    pub fn file(self, db: &'db dyn crate::Db) -> baml_base::SourceFile {
        match self {
            BodyOwnerId::Function(function) => function.file(db),
            BodyOwnerId::Let(let_binding) => let_binding.file(db),
            BodyOwnerId::ParameterDefaults(function) => function.file(db),
        }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerBody {
    Function(Arc<FunctionBody>),
    Let(Arc<LetBody>),
    ParameterDefaults(Arc<crate::signature::FunctionParameterDefaults>),
}

impl OwnerBody {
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
        }
    }
}

pub fn body<'db>(db: &'db dyn crate::Db, owner: BodyOwnerId<'db>) -> OwnerBody {
    match owner {
        BodyOwnerId::Function(function) => OwnerBody::Function(function_body(db, function)),
        BodyOwnerId::Let(let_binding) => OwnerBody::Let(let_body(db, let_binding)),
        BodyOwnerId::ParameterDefaults(function) => OwnerBody::ParameterDefaults(
            crate::signature::function_parameter_defaults(db, function),
        ),
    }
}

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
    }
}

pub fn body_scope<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
) -> Option<crate::scope::ScopeId<'db>> {
    match owner {
        BodyOwnerId::Function(function) => crate::item_data::function_scope(db, function),
        BodyOwnerId::Let(let_binding) => crate::item_data::let_scope(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => crate::item_data::function_scope(db, function),
    }
}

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
