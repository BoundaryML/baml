use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{function_data, function_llm_meta, function_source_map, let_data},
    package::package_items,
};
use baml_compiler2_hir_ty::package_interface::package_interface;
use baml_db::{Name, ProjectDatabase};

use crate::{
    param_schema,
    param_schema::{ParamSchema, TypeSchema},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    LanguageInternal,
    Companion,
    AliasedCarrier,
    StdlibInternal,
    Public,
}

pub(crate) fn surface_of(
    db: &dyn baml_compiler2_hir::Db,
    name: &Name,
    def: Definition<'_>,
) -> Surface {
    let metadata = match def {
        Definition::Function(func) => Some(function_data(db, func).metadata),
        Definition::Class(_)
        | Definition::Enum(_)
        | Definition::Interface(_)
        | Definition::TypeAlias(_)
        | Definition::Let(_) => None,
    };
    if metadata.is_some_and(|metadata| metadata.is_language_internal) {
        return Surface::LanguageInternal;
    }
    if let Definition::Let(binding) = def
        && matches!(
            let_data(db, binding).origin,
            baml_compiler2_ast::LetOrigin::TestFile | baml_compiler2_ast::LetOrigin::TestList
        )
    {
        return Surface::LanguageInternal;
    }
    if let Some(metadata) = metadata {
        use baml_compiler2_ast::ast::FunctionOrigin;
        match metadata.origin {
            FunctionOrigin::UserDefined => {}
            FunctionOrigin::Companion
            | FunctionOrigin::Internal
            | FunctionOrigin::AutoDerive
            | FunctionOrigin::TestInitializer => {
                return Surface::Companion;
            }
        }
    }
    if let Definition::Class(class) = def
        && is_aliased_carrier(db, class)
    {
        return Surface::AliasedCarrier;
    }
    if is_stdlib_internal(db, name.as_str(), def.file(db)) {
        return Surface::StdlibInternal;
    }
    Surface::Public
}

fn is_aliased_carrier(
    db: &dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'_>,
) -> bool {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let pkg = baml_compiler2_hir::file_package::file_package(db, class.file(db));
    let decl = baml_type::DeclName::in_root(pkg.root, pkg.namespace_path, data.name.clone());
    baml_type::type_kind::builtin_companion_of_decl(
        baml_compiler2_hir::package::lang_roots(db),
        &decl,
    )
    .is_some_and(|companion| companion.members_reachable_without_carrier)
}

pub(crate) fn offered_in_completion(
    db: &dyn baml_compiler2_hir::Db,
    name: &Name,
    def: Definition<'_>,
) -> bool {
    match surface_of(db, name, def) {
        Surface::LanguageInternal | Surface::Companion | Surface::AliasedCarrier => false,
        Surface::StdlibInternal | Surface::Public => true,
    }
}

const INTERNAL_PREFIX: &str = "_";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Internals {
    Hide,
    Show,
}

impl Internals {
    pub fn for_query(query: &str) -> Self {
        if query
            .split(|c: char| c.is_whitespace() || c == '.')
            .any(|word| word.starts_with(INTERNAL_PREFIX))
        {
            Self::Show
        } else {
            Self::Hide
        }
    }

    pub fn hides(
        self,
        db: &dyn baml_compiler2_hir::Db,
        name: &str,
        declared_in: baml_base::SourceFile,
    ) -> bool {
        self == Self::Hide && is_stdlib_internal(db, name, declared_in)
    }
}

fn is_stdlib_internal(
    db: &dyn baml_compiler2_hir::Db,
    name: &str,
    declared_in: baml_base::SourceFile,
) -> bool {
    name.starts_with(INTERNAL_PREFIX)
        && declared_in.source_root(db).kind(db) == baml_base::SourceRootKind::Stdlib
}

#[derive(Debug, Clone)]
pub struct FunctionSymbol {
    pub name: String,
    pub signature: String,
    pub source_position: FunctionSourcePosition,
    pub origin: FunctionOrigin,
    pub is_llm: bool,
    pub client_name: Option<String>,
    pub is_sub_function: bool,
    pub params: Option<Vec<ParamSchema>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSourcePosition {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone)]
pub struct FunctionListing {
    pub functions: Vec<FunctionSymbol>,
    pub types: std::collections::BTreeMap<String, TypeSchema>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionOrigin {
    UserDefined,
    Companion,
    Internal,
    AutoDerive,
}

impl From<baml_compiler2_ast::ast::FunctionOrigin> for FunctionOrigin {
    fn from(origin: baml_compiler2_ast::ast::FunctionOrigin) -> Self {
        match origin {
            baml_compiler2_ast::ast::FunctionOrigin::UserDefined => Self::UserDefined,
            baml_compiler2_ast::ast::FunctionOrigin::Companion => Self::Companion,
            baml_compiler2_ast::ast::FunctionOrigin::Internal
            | baml_compiler2_ast::ast::FunctionOrigin::TestInitializer => Self::Internal,
            baml_compiler2_ast::ast::FunctionOrigin::AutoDerive => Self::AutoDerive,
        }
    }
}

pub fn list_functions_with_metadata(
    db: &ProjectDatabase,
    package: baml_base::SourceRoot,
) -> FunctionListing {
    let pkg = package_items(db, package);
    let iface = package_interface(db, package);
    let mut functions = Vec::new();
    let mut types = std::collections::BTreeMap::new();
    for (namespace_path, ns_items) in &pkg.namespaces {
        for (name, defn) in &ns_items.values {
            if let Definition::Function(func_loc) = defn {
                let llm_meta = function_llm_meta(db, *func_loc);
                let is_llm = llm_meta.is_some();
                let client_name = llm_meta
                    .as_ref()
                    .and_then(|meta| meta.client_name.as_ref())
                    .map(std::string::ToString::to_string);

                let is_sub_function = name.as_str().contains('@');

                let function = function_data(db, *func_loc);
                let origin: FunctionOrigin = function.metadata.origin.into();
                let params = if is_sub_function || origin != FunctionOrigin::UserDefined {
                    None
                } else {
                    param_schema::function_param_schemas(
                        db,
                        *func_loc,
                        iface,
                        namespace_path,
                        name,
                        is_llm,
                        &mut types,
                    )
                };

                functions.push(FunctionSymbol {
                    name: playground_function_name(namespace_path, name),
                    signature: render_function_signature(function),
                    source_position: function_source_position(db, *func_loc),
                    origin,
                    is_llm,
                    client_name,
                    is_sub_function,
                    params,
                });
            }
        }
    }
    functions.sort_by(|a, b| a.name.cmp(&b.name));
    FunctionListing { functions, types }
}

fn render_function_signature(function: &baml_compiler2_hir::item_data::FunctionData) -> String {
    let generic_params = function
        .generic_params
        .iter()
        .map(|param| {
            if param.bounds.is_empty() {
                return param.name.to_string();
            }
            let bounds = param
                .bounds
                .iter()
                .map(|&id| function.type_refs.display(id).to_string())
                .collect::<Vec<_>>()
                .join(" & ");
            format!("{} extends {bounds}", param.name)
        })
        .collect::<Vec<_>>();
    let generics = if generic_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", generic_params.join(", "))
    };
    let params = function
        .params
        .iter()
        .map(|param| {
            let optional = if param.has_default { "?" } else { "" };
            match param.type_ref {
                Some(id) => format!(
                    "{}{optional}: {}",
                    param.name,
                    function.type_refs.display(id)
                ),
                None => param.name.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let return_type = function
        .return_type
        .map(|id| format!(" -> {}", function.type_refs.display(id)))
        .unwrap_or_default();
    let throws = function
        .throws
        .map(|id| format!(" throws {}", function.type_refs.display(id)))
        .unwrap_or_else(|| " throws never".to_string());
    format!(
        "function {}{generics}({params}){return_type}{throws}",
        function.name
    )
}

fn function_source_position(
    db: &ProjectDatabase,
    function: baml_compiler2_hir::loc::FunctionLoc<'_>,
) -> FunctionSourcePosition {
    let source_file = function.file(db);
    let source_map = function_source_map(db, function);
    let offset: u32 = if source_map.name_span.is_empty() {
        source_map.span.start()
    } else {
        source_map.name_span.start()
    }
    .into();
    let (line, character) = baml_base::line_index::LineIndex::new(source_file.text(db))
        .offset_to_position(offset)
        .unwrap_or_default();
    let file = match source_file.source_root(db).kind(db) {
        baml_base::SourceRootKind::Workspace => source_file.path(db).to_string(),
        baml_base::SourceRootKind::Stdlib
        | baml_base::SourceRootKind::Dependency
        | baml_base::SourceRootKind::Dynamic => {
            db.file_location(source_file).to_string_lossy().into_owned()
        }
    };

    FunctionSourcePosition {
        file,
        line: line.saturating_add(1),
        column: character.saturating_add(1),
    }
}

pub(crate) fn playground_function_name_for_file(
    db: &dyn baml_compiler2_hir::Db,
    source_file: baml_base::SourceFile,
    name: &Name,
) -> String {
    let package_info = baml_compiler2_hir::file_package::file_package(db, source_file);
    playground_function_name(&package_info.namespace_path, name)
}

pub(crate) fn function_name_matches_source_name(
    db: &dyn baml_compiler2_hir::Db,
    source_file: baml_base::SourceFile,
    name: &Name,
    target_name: &str,
) -> bool {
    name.as_str() == target_name
        || playground_function_name_for_file(db, source_file, name) == target_name
}

pub(crate) fn playground_function_name(namespace_path: &[Name], name: &Name) -> String {
    if namespace_path.is_empty() {
        return name.to_string();
    }

    let mut parts = Vec::with_capacity(namespace_path.len() + 1);
    parts.extend(namespace_path.iter().map(ToString::to_string));
    parts.push(name.to_string());
    parts.join(".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDbExt;

    fn make_db() -> (ProjectDatabase, baml_base::SourceRoot) {
        let mut db = ProjectDatabase::new();
        let package = db.workspace(std::path::Path::new("/tmp"));
        (db, package)
    }

    #[test]
    fn playground_function_metadata_preserves_namespace_paths() {
        let (mut db, package) = make_db();
        db.file(
            std::path::Path::new("/tmp/main.baml"),
            "function root_main() -> int { 1 }",
        );
        db.file(
            std::path::Path::new("/tmp/demo/demo.baml"),
            "function demo_func() -> int { 2 }",
        );
        db.file(
            std::path::Path::new("/tmp/demo/inner/inner.baml"),
            "function inner_func() -> int { 3 }",
        );

        let names = list_functions_with_metadata(&db, package)
            .functions
            .into_iter()
            .map(|function| function.name)
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            vec![
                "demo.demo_func".to_string(),
                "demo.inner.inner_func".to_string(),
                "root_main".to_string(),
            ]
        );
    }

    #[test]
    fn playground_function_metadata_includes_signature_and_source_position() {
        let (mut db, package) = make_db();
        let root = std::path::Path::new("/tmp")
            .canonicalize()
            .unwrap_or_else(|_| "/tmp".into());
        db.file(
            root.join("demo/main.baml"),
            "\n\nfunction transform<T extends string>(value: T, count: int) -> T throws Error {\n  value\n}",
        );

        let functions = list_functions_with_metadata(&db, package).functions;
        let function = functions
            .iter()
            .find(|function| function.name == "demo.transform")
            .expect("transform should be listed");

        assert_eq!(
            function.signature,
            "function transform<T extends string>(value: T, count: int) -> T throws Error"
        );
        assert_eq!(
            function.source_position,
            FunctionSourcePosition {
                file: "demo/main.baml".to_string(),
                line: 3,
                column: 10,
            }
        );
    }
}
