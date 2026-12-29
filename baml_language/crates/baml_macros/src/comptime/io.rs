//! Which functions do I/O: `comptime` code gives the same program every time.

use std::collections::HashMap;

use baml_compiler2_ast::ExprId;
use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRootKind,
    baml_compiler2_hir::{
        body::{BodyOwnerId, FunctionBody, body_source_map, function_body},
        file_package::file_package,
        item_data::{MethodOwner, class_data, function_data, method_owner},
        loc::{DeclRef, FunctionLoc},
    },
    baml_compiler2_hir_ty::infer::infer_body,
};
use text_size::TextRange;

/// The namespaces of `baml` where every function that is not BAML code does I/O.
const NAMESPACES: [&str; 8] = ["env", "fs", "http", "io", "net", "random", "sys", "ws"];

/// The other functions of the standard library that do.
const FUNCTIONS: [(&str, &str); 7] = [
    ("", "_random_byte_count"),
    ("", "_random_in_range"),
    ("glob", "scan"),
    ("path", "_absolute"),
    ("time", "now"),
    ("time", "system_timezone"),
    ("archive", "read_file"),
];

#[derive(Default)]
pub(super) struct Io<'db> {
    /// What each function uses: the first function of the standard library that
    /// does I/O. A function that is being looked at has `None`.
    known: HashMap<FunctionLoc<'db>, Option<String>>,
}

impl<'db> Io<'db> {
    /// The calls in the functions of `file` that do I/O, with a message for each.
    pub(super) fn errors(
        &mut self,
        db: &'db ProjectDatabase,
        file: SourceFile,
    ) -> Vec<(TextRange, String)> {
        let mut errors = Vec::new();
        for owner in baml_db::baml_compiler2_hir::body::file_body_owners(db, file) {
            let Some(source_map) = body_source_map(db, owner) else {
                continue;
            };
            for (expression, function) in functions(db, owner) {
                let Some(used) = self.used_by(db, function) else {
                    continue;
                };
                let direct = display_name(db, function);
                let message = if direct == used {
                    format!("`{used}` does I/O, which is not possible at compile time")
                } else {
                    format!(
                        "`{direct}` uses `{used}`, which does I/O, and that is not possible at \
                         compile time"
                    )
                };
                errors.push((source_map.expr_span(expression), message));
            }
        }
        errors.sort_by_key(|(range, _)| range.start());
        errors
    }

    fn used_by(&mut self, db: &'db ProjectDatabase, function: FunctionLoc<'db>) -> Option<String> {
        if let Some(known) = self.known.get(&function) {
            return known.clone();
        }
        self.known.insert(function, None);
        let used = if does_io(db, function) {
            Some(display_name(db, function))
        } else {
            functions(db, BodyOwnerId::Function(function))
                .into_iter()
                .find_map(|(_, called)| self.used_by(db, called))
        };
        // The user knows `baml.fs.read`, not what that uses.
        let used = used.map(|used| {
            if is_std(db, function) {
                display_name(db, function)
            } else {
                used
            }
        });
        self.known.insert(function, used.clone());
        used
    }
}

/// The functions that the code of `owner` names, and where.
fn functions<'db>(
    db: &'db ProjectDatabase,
    owner: BodyOwnerId<'db>,
) -> Vec<(ExprId, FunctionLoc<'db>)> {
    if let BodyOwnerId::Function(function) = owner
        && !matches!(*function_body(db, function), FunctionBody::Expr(_))
    {
        return vec![];
    }
    let inferred = infer_body(db, owner);
    let members = inferred
        .member_resolutions
        .iter()
        .map(|(expression, resolution)| (*expression, resolution));
    let paths = inferred
        .path_resolutions
        .iter()
        .flat_map(|(expression, path)| {
            path.members
                .iter()
                .filter_map(|member| Some((*expression, member.resolution.as_ref()?)))
        });
    let mut found: Vec<_> = members
        .chain(paths)
        .filter_map(|(expression, resolution)| match resolution.callable(db)? {
            DeclRef::Source(function) => Some((expression, function)),
            DeclRef::External(_) => None,
        })
        .collect();
    found.sort_by_key(|(expression, _)| *expression);
    found
}

fn is_std(db: &ProjectDatabase, function: FunctionLoc) -> bool {
    function.file(db).source_root(db).kind(db) == SourceRootKind::Stdlib
}

fn does_io(db: &ProjectDatabase, function: FunctionLoc) -> bool {
    if !is_std(db, function) {
        return false;
    }
    let package = file_package(db, function.file(db));
    let name = &function_data(db, function).name;
    let namespace = package.namespace_path.first();
    let namespace = namespace.map_or("", |name| name.as_str());
    let package_name = package.root.self_name(db);
    match package_name.as_ref().map(Name::as_str) {
        // Everything there is about models.
        Some("ai") => true,
        Some("baml") => {
            matches!(*function_body(db, function), FunctionBody::Builtin(_))
                && (NAMESPACES.contains(&namespace) && name.as_str() != "panic"
                    || FUNCTIONS.contains(&(namespace, name.as_str())))
        }
        _ => false,
    }
}

/// `baml.fs.read`, `Order.load` or `load`.
fn display_name(db: &ProjectDatabase, function: FunctionLoc) -> String {
    let mut path = Vec::new();
    if is_std(db, function) {
        let package = file_package(db, function.file(db));
        path.extend(package.root.self_name(db).map(|name| name.to_string()));
        path.extend(package.namespace_path.iter().map(ToString::to_string));
    }
    if let Some(MethodOwner::Class(class)) = method_owner(db, function) {
        path.push(class_data(db, class).name.to_string());
    }
    path.push(function_data(db, function).name.to_string());
    path.join(".")
}
