//! What a package declares, whether the compiler has its source or only its
//! interface, as for a package that `reflect.Package.compile` is given.

use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot,
    baml_compiler2_hir::{
        contributions::Definition,
        file_package::file_package,
        item_data::function_data,
        namespace::namespace_declares,
        package::{package_items, path_package},
        type_ref::TypeRefKind,
    },
    baml_compiler2_hir_ty::package_interface::{
        callback_param_names, exported_function_row, exported_type_row, exports_value,
        mounted_interface,
    },
};

/// A namespace of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) root: SourceRoot,
    pub(crate) namespace: Vec<Name>,
}

impl Place {
    pub(crate) fn of(db: &ProjectDatabase, file: SourceFile) -> Self {
        let package = file_package(db, file);
        Self {
            root: package.root,
            namespace: package.namespace_path,
        }
    }

    pub(crate) fn declares(&self, db: &ProjectDatabase, name: &Name, is_type: bool) -> bool {
        let Self { root, namespace } = self;
        match (mounted_interface(db, *root).is_some(), is_type) {
            (true, true) => exported_type_row(db, *root, namespace, name).is_some(),
            (true, false) => {
                exported_type_row(db, *root, namespace, name).is_some()
                    || exports_value(db, *root, namespace, name)
            }
            (false, true) => (package_items(db, *root).lookup_type(namespace, name)).is_some(),
            (false, false) => namespace_declares(db, *root, namespace, name),
        }
    }

    pub(crate) fn declares_function(&self, db: &ProjectDatabase, name: &Name) -> bool {
        let Self { root, namespace } = self;
        if mounted_interface(db, *root).is_some() {
            return exported_function_row(db, *root, namespace, name).is_some();
        }
        let item = package_items(db, *root).lookup_value(namespace, name);
        matches!(item, Some(Definition::Function(_)))
    }

    /// The names of what the function `path` gives to the function that is its first
    /// parameter, like `ctx` and `role` of `ai.prompt`.
    pub(crate) fn names_given_by(&self, db: &ProjectDatabase, path: &[Name]) -> Vec<Name> {
        self.first_parameters(db, path).unwrap_or_default()
    }

    fn first_parameters(&self, db: &ProjectDatabase, path: &[Name]) -> Option<Vec<Name>> {
        let (root, namespace, name) = match path {
            [name] => (self.root, self.namespace.as_slice(), name),
            [first, namespace @ .., name] => (path_package(db, self.root, first)?, namespace, name),
            [] => return None,
        };
        if mounted_interface(db, root).is_some() {
            let function = exported_function_row(db, root, namespace, name)?;
            return Some(callback_param_names(function));
        }
        let Definition::Function(function) =
            package_items(db, root).lookup_value(namespace, name)?
        else {
            return None;
        };
        let function = function_data(db, function);
        let first = function.params.first()?.type_ref?;
        let TypeRefKind::Function { params, .. } = &function.type_refs[first].kind else {
            return None;
        };
        Some(
            params
                .iter()
                .filter_map(|param| param.name.clone())
                .collect(),
        )
    }
}

/// What to call the package `to` in a message about `from`, which can see it.
pub(crate) fn describe(db: &ProjectDatabase, from: SourceRoot, to: SourceRoot) -> String {
    // The shortest way there.
    let mut found: Vec<(SourceRoot, Vec<&Name>)> = vec![(from, Vec::new())];
    let mut next = 0;
    while let Some((root, path)) = found.get(next).cloned() {
        if root == to {
            let Some((name, by)) = path.split_last() else {
                return "this package".to_string();
            };
            let by: Vec<String> = by.iter().rev().map(|by| format!(" of `{by}`")).collect();
            return format!("the package `{name}`{}", by.concat());
        }
        for edge in root.dependencies(db) {
            if !found.iter().any(|(root, _)| *root == edge.root) {
                let mut path = path.clone();
                path.push(&edge.name);
                found.push((edge.root, path));
            }
        }
        next += 1;
    }
    "a package".to_string()
}
