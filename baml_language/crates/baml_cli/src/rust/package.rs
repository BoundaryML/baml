//! Generates the Rust crates of a BAML package that has Rust functions.
//!
//! [`baml_rust_workspace::package`] writes the code. This module asks the
//! compiler what the package has.

use std::{collections::HashMap, convert::Infallible, path::Path};

use anyhow::{Context as _, Result};
use baml_bcu::{BcuModule, FuncKey, mangle_package_id, mir::MirFunctionKind};
use baml_db::{
    ProjectDatabase, SourceRoot,
    baml_compiler2_hir::package::{lang_roots, visible_packages},
    baml_compiler2_hir_ty::package_interface::{package_interface, rust_interface_digest},
    outside_suffix,
};
use baml_rust_workspace::package::{
    GeneratedPackage, Locations, PackageId, PackageInput, PackageInterface, RustFunction,
    VisiblePackage, generate_package,
};

/// The name that a package has for itself.
const OWN_NAME: &str = "root";

/// Generates the crates of the package `name` at `root`, for the project at
/// `home`.
pub(crate) fn generate(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &Path,
    (name, suffix): (&str, Option<&str>),
    bcu: &BcuModule,
    locations: &Locations,
) -> Result<GeneratedPackage> {
    let lang = lang_roots(db);
    let visible = visible_packages(db, root);
    let ids: HashMap<SourceRoot, PackageId> = visible
        .iter()
        .enumerate()
        .map(|(index, package)| (*package, PackageId(index)))
        .collect();
    let interfaces: Vec<PackageInterface> = visible
        .iter()
        .map(|package| {
            // A package only mentions what it depends on, so its types are from
            // packages that are visible here too.
            let interface = package_interface(db, *package)
                .try_map_heads(&mut |head| Ok::<_, Infallible>(head.map_key(|root| ids[root])));
            match interface {
                Ok(interface) => interface,
                Err(never) => match never {},
            }
        })
        .collect();

    let edges = root.dependencies(db);
    let packages = visible
        .iter()
        .zip(&interfaces)
        .map(|(package, interface)| {
            let language = lang.package_of(*package);
            let module = if *package == root {
                Some(OWN_NAME.to_owned())
            } else {
                edges
                    .iter()
                    .find(|edge| edge.root == *package)
                    .map(|edge| edge.name.to_string())
            };
            let visible = VisiblePackage {
                module,
                symbol_id: mangle_package_id(
                    language,
                    &rust_interface_digest(db, *package),
                    outside_suffix(db, home, *package).as_deref(),
                ),
                interface,
                is_baml: language == Some(baml_db::LangPackage::Baml),
            };
            (ids[package], visible)
        })
        .collect();

    let input = PackageInput {
        name,
        suffix,
        own: ids[&root],
        packages,
        functions: rust_functions(bcu),
    };
    generate_package(&input, locations)
        .with_context(|| format!("cannot generate the Rust code of package `{name}`"))
}

fn rust_functions(bcu: &BcuModule) -> Vec<RustFunction<'_>> {
    let mut functions = Vec::new();
    for function in bcu.funcs.locals() {
        let MirFunctionKind::Builtin {
            rust: Some(meta), ..
        } = &function.body.kind
        else {
            continue;
        };
        let (namespace, class, name) = match &function.key {
            FuncKey::Free(path) => (path.namespace().clone(), None, path.name().clone()),
            // The type of a method is in the same package. The generator reports
            // functions of interfaces by name, as it has no trait for them.
            FuncKey::Method { class: ty, name }
            | FuncKey::InterfaceDefault {
                interface: ty,
                name,
            }
            | FuncKey::DefaultImplMethod {
                interface: ty,
                name,
            } => {
                let ty = &bcu.type_defs.locals()[ty.as_usize()];
                (ty.namespace.clone(), Some(ty.name.clone()), name.clone())
            }
            FuncKey::ImplMethod { name, .. } => (Vec::new(), None, name.clone()),
            FuncKey::GlobalInit(_)
            | FuncKey::PackageInit
            | FuncKey::TestInit
            | FuncKey::TagThunk { .. }
            | FuncKey::FunctionTagThunk { .. } => continue,
        };
        functions.push(RustFunction {
            namespace,
            class,
            name,
            meta,
            signature: function
                .body
                .signature
                .as_ref()
                .expect("a function that is written in a file has a signature"),
        });
    }
    functions
}
