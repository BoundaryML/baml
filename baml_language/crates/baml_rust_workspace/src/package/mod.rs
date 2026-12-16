//! The Rust code that is generated for a BAML package with Rust functions.
//!
//! A package gets two crates. `baml_auth` has its types and the traits to
//! implement, and the package's own Rust crate depends on it. `connectors_auth`
//! has the `extern "C"` functions that compiled BAML calls, and depends on both.
//! The package's own crate is written once, as a start, and is then the user's.

mod emit_connectors;
mod emit_traits;
mod emit_types;
mod plan;
mod syntax;
mod types;

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use baml_bcu::{RustFnMeta, mir::RuntimeSignature};
use baml_type::Name;
use emit_traits::{TRAITS_MODULE, associated_types, trait_path};
use plan::{Owner, Traits};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syntax::{Paths, Syntax};
use types::{ItemPath, Types};
pub use types::{PackageId, PackageInterface, TypeName, VisiblePackage};

use crate::{
    ident::{cargo_slug, format_rust, rust_ident},
    mod_lines, slashes,
};

/// The generated crate of package `auth` is `baml_auth`.
const TYPES_PREFIX: &str = "baml_";
const CONNECTORS_PREFIX: &str = "connectors_";

/// What `link!` calls the user's `Package`, whatever its name is.
const PACKAGE_ALIAS: &str = "BamlPackage";

/// The feature that makes each `baml_todo!` a compile error.
pub const STRICT_FEATURE: &str = "strict";

/// A package with Rust functions or Rust classes.
pub struct PackageInput<'a> {
    pub name: &'a str,
    pub own: PackageId,
    /// The package itself and everything it depends on.
    pub packages: HashMap<PackageId, VisiblePackage<'a>>,
    pub functions: Vec<RustFunction<'a>>,
}

/// A `rust function` of the package, as the compiler describes it.
pub struct RustFunction<'a> {
    pub namespace: Vec<Name>,
    /// The class that it is a method of.
    pub class: Option<Name>,
    pub name: Name,
    pub meta: &'a RustFnMeta,
    pub signature: &'a RuntimeSignature,
}

impl RustFunction<'_> {
    /// As BAML writes it, such as `root.oauth.login`.
    fn path(&self) -> String {
        std::iter::once("root")
            .chain(self.namespace.iter().map(Name::as_str))
            .chain(self.class.iter().map(Name::as_str))
            .chain(std::iter::once(self.name.as_str()))
            .collect::<Vec<_>>()
            .join(".")
    }
}

/// Where the crates are, for the paths in their `Cargo.toml` files.
pub struct Locations {
    /// The folder of `baml_native_rt`.
    pub runtime: PathBuf,
    /// From the folder of the connectors to that of the package's own crate.
    pub user_crate: PathBuf,
    /// The name in the package's own `Cargo.toml`.
    pub user_crate_name: String,
    /// From the folder of the connectors to that of the types.
    pub types_crate: PathBuf,
}

/// A crate to write to a folder. Paths are relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedCrate {
    pub name: String,
    pub files: BTreeMap<PathBuf, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedPackage {
    pub types: GeneratedCrate,
    pub connectors: GeneratedCrate,
    /// The first `lib.rs` of the package.
    pub starter: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    #[error("`{0}` is a Rust function in an `implements` block, which does not work yet")]
    NotDeclared(String),
    #[error(
        "`{0}` cannot have Rust methods, because its Rust trait would have the same name as that \
         of the namespace. Rename the class, for example to `NamespaceInfo`"
    )]
    ClassNamedNamespace(String),
    #[error("`{0}` is both a namespace and a type, which Rust does not allow. Rename one of them")]
    NamespaceNamedLikeType(String),
    #[error(
        "a package with Rust functions cannot have a dependency named `{0}`. Give it another name \
         in `baml.toml`"
    )]
    DependencyName(String),
    #[error(
        "`{0}` cannot be used in a package with Rust functions, because Rust already has a type \
         with that name. Rename it"
    )]
    NamedLikePrimitive(String),
}

/// The name of the crate with the types of `package`.
#[must_use]
pub fn types_crate_name(package: &str) -> String {
    format!("{TYPES_PREFIX}{}", cargo_slug(package))
}

/// The name of the crate that connects `package` to compiled BAML.
#[must_use]
pub fn connectors_crate_name(package: &str) -> String {
    format!("{CONNECTORS_PREFIX}{}", cargo_slug(package))
}

/// [`connectors_crate_name`] of the package that has the types crate `types`.
#[must_use]
pub fn connectors_of_types_crate(types: &str) -> String {
    let package = types.strip_prefix(TYPES_PREFIX).unwrap_or(types);
    format!("{CONNECTORS_PREFIX}{package}")
}

/// Generates the crates of a package.
///
/// # Errors
/// If the package uses a name that Rust cannot have, or a kind of Rust function
/// that does not work yet.
pub fn generate_package(
    input: &PackageInput<'_>,
    locations: &Locations,
) -> Result<GeneratedPackage, PackageError> {
    let mut modules = input.packages.values().filter_map(|p| p.module.as_deref());
    if let Some(taken) = modules.find(|name| [TRAITS_MODULE, "glue"].contains(name)) {
        return Err(PackageError::DependencyName(taken.to_owned()));
    }
    let mut types = Types::new(input.own, &input.packages);
    types.add_own_types();
    let traits = plan::traits(input, &mut types)?;
    types.finish();

    let types_name = types_crate_name(input.name);
    let starter = starter(&types, &traits, &types_name);
    Ok(GeneratedPackage {
        types: GeneratedCrate {
            files: BTreeMap::from([
                (
                    "Cargo.toml".into(),
                    types_manifest(&types_name, &locations.runtime),
                ),
                ("src/lib.rs".into(), types_crate(&types, &traits)?),
            ]),
            name: types_name.clone(),
        },
        connectors: {
            let name = connectors_crate_name(input.name);
            GeneratedCrate {
                files: BTreeMap::from([
                    (
                        "Cargo.toml".into(),
                        connectors_manifest(&name, &types_name, locations),
                    ),
                    (
                        "src/lib.rs".into(),
                        connectors_crate(&types, &traits, &types_name),
                    ),
                ]),
                name,
            }
        },
        starter,
    })
}

const DO_NOT_EDIT: &str = "// Written by baml. Your changes would be lost.\n\n";

// ── Crates ───────────────────────────────────────────────────────────────────

/// Stands in for the types crate `name` of a package that baml has not looked at
/// yet, so that Cargo can load a workspace with it.
#[must_use]
pub fn placeholder_crate(name: &str, runtime: &Path) -> GeneratedCrate {
    let code = "compile_error!(\"run `baml check` in this project first\");\n";
    GeneratedCrate {
        name: name.to_owned(),
        files: [
            ("src/lib.rs".into(), format!("{DO_NOT_EDIT}{code}")),
            ("Cargo.toml".into(), types_manifest(name, runtime)),
        ]
        .into(),
    }
}

fn types_manifest(name: &str, runtime: &Path) -> String {
    let runtime = slashes(runtime);
    format!(
        "# Written by baml. Your changes would be lost.\n\
         [package]\n\
         name = \"{name}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [lib]\n\
         doctest = false\n\
         test = false\n\
         \n\
         [lints]\n\
         \n\
         [features]\n\
         {STRICT_FEATURE} = []\n\
         serde = [\"baml_native_rt/serde\"]\n\
         \n\
         [dependencies]\n\
         baml_native_rt = {{ path = \"{runtime}\", features = [\"tokio\"] }}\n"
    )
}

fn connectors_manifest(name: &str, types_name: &str, locations: &Locations) -> String {
    format!(
        "# Written by baml. Your changes would be lost.\n\
         [package]\n\
         name = \"{name}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [lib]\n\
         doctest = false\n\
         test = false\n\
         \n\
         [lints]\n\
         \n\
         [features]\n\
         {STRICT_FEATURE} = [\"{types_name}/{STRICT_FEATURE}\"]\n\
         \n\
         [dependencies]\n\
         {types_name} = {{ path = \"{}\" }}\n\
         {USER_CRATE} = {{ package = \"{}\", path = \"{}\" }}\n",
        slashes(&locations.types_crate),
        locations.user_crate_name,
        slashes(&locations.user_crate),
    )
}

/// What the connectors call the package's own crate, whatever its name is.
const USER_CRATE: &str = "user_crate";

fn types_crate(types: &Types<'_>, traits: &Traits) -> Result<String, PackageError> {
    let syntax = Syntax::full(types, quote!(crate));
    let mut data = Module::default();
    for (path, item) in &types.items {
        data.at(&path.modules)
            .items
            .push(emit_types::item(&syntax, path, item));
    }
    if let Some(path) = types.items.keys().find(|path| data.has(path)) {
        return Err(PackageError::NamespaceNamedLikeType(path.dotted()));
    }
    let is_primitive = |path: &&ItemPath| ["bool", "f64", "i64"].contains(&&*path.name);
    if let Some(path) = types.items.keys().find(is_primitive) {
        return Err(PackageError::NamedLikePrimitive(path.dotted()));
    }
    let mut implemented = Module::default();
    for (path, item) in traits {
        implemented
            .at(&path.modules)
            .items
            .push(emit_traits::emit_trait(&syntax, traits, path, item));
    }
    if let Some(path) = traits.keys().find(|path| implemented.has(path)) {
        return Err(PackageError::NamespaceNamedLikeType(path.dotted()));
    }
    let classes = traits.values().flat_map(|item| item.owner.rust_classes());
    let class_objects = classes.map(|class| {
        let symbol = format_ident!("{}", types.symbol_of_rust_class(class));
        quote! {
            #[doc(hidden)]
            pub fn #symbol() -> crate::glue::RustClassObject {
                unsafe { crate::glue::RustClassObject::new(crate::glue::symbol!(#symbol)) }
            }
        }
    });
    let throws = emit_types::throws(&syntax);
    let (data, implemented) = (data.emit(), implemented.emit());
    let impls = format_ident!("{TRAITS_MODULE}");
    let code = format_rust(&quote! {
        //! The types of a BAML package, and the traits for its Rust functions.

        #![allow(
            unsafe_code,
            non_camel_case_types,
            non_snake_case,
            dead_code,
            unreachable_code,
            clippy::all,
            clippy::pedantic
        )]

        #[doc(hidden)]
        pub use ::baml_native_rt::api::glue;
        pub use ::baml_native_rt::api::*;

        #throws
        #data

        /// What you implement: one trait per namespace, and one per class with
        /// Rust methods.
        pub mod #impls {
            #implemented
            #(#class_objects)*
        }
    });
    let macros = macros(traits, types);
    Ok(format!("{DO_NOT_EDIT}{code}\n{macros}"))
}

fn connectors_crate(types: &Types<'_>, traits: &Traits, types_name: &str) -> String {
    let types_name = rust_ident(types_name);
    let user = format_ident!("{USER_CRATE}");
    let (krate, user) = (quote!(::#types_name), quote!(::#user));
    let syntax = Syntax::full(types, krate.clone());
    let code = emit_connectors::connectors(&syntax, traits, &krate, &user);
    let code = format_rust(&quote! {
        //! Connects the package's Rust functions to compiled BAML.

        #![allow(unsafe_code, clippy::all, clippy::pedantic)]

        #code
    });
    format!("{DO_NOT_EDIT}{code}")
}

/// The modules of a generated crate.
#[derive(Default)]
struct Module {
    items: Vec<TokenStream>,
    children: BTreeMap<String, Self>,
}

impl Module {
    fn at(&mut self, modules: &[String]) -> &mut Self {
        modules.iter().fold(self, |module, name| {
            module.children.entry(name.clone()).or_default()
        })
    }

    /// Whether there is a module with the name of this item.
    fn has(&self, path: &ItemPath) -> bool {
        let parent = path
            .modules
            .iter()
            .try_fold(self, |module, name| module.children.get(name));
        parent.is_some_and(|parent| parent.children.contains_key(&path.name))
    }

    fn emit(&self) -> TokenStream {
        let items = &self.items;
        let children = self.children.iter().map(|(name, module)| {
            let name = rust_ident(name);
            let module = module.emit();
            quote!(pub mod #name { #module })
        });
        quote!(#(#items)* #(#children)*)
    }
}

// ── Macros ───────────────────────────────────────────────────────────────────

/// `baml_todo!` and `link!`, which run in the package's own crate.
fn macros(traits: &Traits, types: &Types<'_>) -> String {
    let krate = quote!($crate);
    let namespace_of = |class: &ItemPath| {
        let path = ItemPath {
            modules: class.modules.clone(),
            name: plan::NAMESPACE_TRAIT.to_owned(),
        };
        trait_path(&krate, &path)
    };

    let mut body = String::new();
    for (path, item) in traits {
        let this = trait_path(&krate, path);
        if item.owner != Owner::RustClass {
            let _ = writeln!(
                body,
                "        const _: () = {{\n            \
                 const fn has_rust_code<T: {this}>() {{}}\n            \
                 has_rust_code::<$package>();\n        }};",
                this = spell(&this),
            );
        }
        for (name, class) in associated_types(path, item) {
            let namespace = namespace_of(class);
            let class_name = rust_ident(&class.name);
            if this.to_string() == namespace.to_string() {
                let symbol = types.symbol_of_rust_class(class);
                let _ = writeln!(
                    body,
                    "        impl $crate::glue::RustClass for <$package as {}>::{class_name} {{\n            \
                     fn class() -> $crate::glue::RustClassObject {{\n                \
                     $crate::{TRAITS_MODULE}::{symbol}()\n            }}\n        }}",
                    spell(&namespace),
                );
                continue;
            }
            // The same class in another trait has to be the same struct.
            let target = match item.owner {
                Owner::RustClass => format!(
                    "<$package as {}>::{}",
                    spell(&namespace_of(path)),
                    rust_ident(&path.name)
                ),
                _ => "$package".to_owned(),
            };
            let _ = writeln!(
                body,
                "        const _: fn(<{target} as {}>::{name}) -> <$package as {}>::{class_name} =\n            \
                 |same_struct| same_struct;",
                spell(&this),
                spell(&namespace),
            );
        }
    }

    format!(
        r#"/// Marks a Rust function that is not written yet. Calling it raises the BAML
/// panic `baml.panics.Todo`.
#[cfg(not(feature = "{STRICT_FEATURE}"))]
#[macro_export]
macro_rules! baml_todo {{
    ($name:literal) => {{
        $crate::glue::todo($name)
    }};
}}

/// Marks a Rust function that is not written yet.
#[cfg(feature = "{STRICT_FEATURE}")]
#[macro_export]
macro_rules! baml_todo {{
    ($name:literal) => {{
        ::std::compile_error!(::std::concat!("`", $name, "` isn't written yet"))
    }};
}}

/// Defines the struct that implements the package's functions, and checks that
/// nothing is missing.
#[macro_export]
macro_rules! link {{
    ($(#[$attribute:meta])* $visibility:vis struct $package:ident $(;)?) => {{
        $(#[$attribute])*
        $visibility struct $package;

        #[doc(hidden)]
        pub type {PACKAGE_ALIAS} = $package;

{body}    }};
}}
"#
    )
}

/// A path without the spaces that tokens get.
fn spell(path: &TokenStream) -> String {
    path.to_string().replace(' ', "")
}

// ── Starter code ─────────────────────────────────────────────────────────────

/// The first `lib.rs`, with a `baml_todo!` in every function.
fn starter(types: &Types<'_>, traits: &Traits, types_name: &str) -> String {
    let syntax = Syntax::short(types);
    let package = format_ident!("Package");
    let impls: Vec<TokenStream> = traits
        .iter()
        .map(|(path, item)| emit_traits::starter_impl(&syntax, path, item, &package))
        .collect();
    let structs: Vec<TokenStream> = traits
        .values()
        .flat_map(|item| item.owner.rust_classes())
        .map(|class| {
            let name = syntax.struct_name(class);
            quote!(pub struct #name;)
        })
        .collect();
    let has_functions = traits.values().any(|item| !item.functions.is_empty());
    let Paths::Short(uses) = syntax.paths else {
        unreachable!("starter code has short paths");
    };
    let mut uses = uses.into_inner();
    let arc = uses.remove("Arc").then(|| {
        quote!(
            use std::sync::Arc;
        )
    });
    uses.insert(TRAITS_MODULE.to_owned());
    if has_functions {
        uses.insert("baml_todo".to_owned());
    }
    let uses = uses
        .iter()
        .map(|path| syn::parse_str::<syn::UseTree>(path).expect("the path of an item"));
    let crate_name = rust_ident(types_name);
    let mut out = format_rust(&quote! {
        #arc
        use #crate_name::{#(#uses),*};
    });
    let _ = write!(
        out,
        "\n{crate_name}::link!(pub struct {package});\n\n{}",
        mod_lines::EMPTY
    );
    for part in structs.iter().chain(&impls) {
        let part = format_rust(part);
        for (index, line) in part.lines().enumerate() {
            // An empty line between functions, which the formatter leaves out.
            let starts_item = line.starts_with("    fn ") || line.starts_with("    async fn ");
            if index == 0 || (starts_item && index > 1) {
                out.push('\n');
            }
            let _ = writeln!(out, "{line}");
        }
    }
    out
}
