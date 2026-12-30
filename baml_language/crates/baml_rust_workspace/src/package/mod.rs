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

/// The crate in `.baml/rust/versions/`. Cargo only writes the versions of
/// libraries into the user's `Cargo.lock` that a crate in their workspace names.
pub const VERSIONS_CRATE: &str = "outside_versions";

/// A package with Rust functions or Rust classes.
pub struct PackageInput<'a> {
    pub name: &'a str,
    /// What tells it from another package with the same name. Only the names of
    /// its Cargo packages have it. Rust code never sees it.
    pub suffix: Option<&'a str>,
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
    /// Whether the user's workspace has the crate [`VERSIONS_CRATE`].
    pub has_versions: bool,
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

/// The name that the crate of the user's own code gets in `package`. It never is
/// the name of a generated crate, because Cargo allows each name once.
#[must_use]
pub fn user_crate_name(package: &str) -> String {
    if package.starts_with(TYPES_PREFIX) || package.starts_with(CONNECTORS_PREFIX) {
        format!("rust_{package}")
    } else {
        package.to_owned()
    }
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

/// `name`, with the suffix of a package that is not a part of the project.
#[must_use]
pub fn suffixed(name: &str, suffix: Option<&str>) -> String {
    match suffix {
        Some(suffix) => format!("{name}_{suffix}"),
        None => name.to_owned(),
    }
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
    let types_package = suffixed(&types_name, input.suffix);
    let starter = starter(&types, &traits, &types_name);
    Ok(GeneratedPackage {
        types: GeneratedCrate {
            files: BTreeMap::from([
                (
                    "Cargo.toml".into(),
                    types_manifest(
                        &types_package,
                        &types_name,
                        &locations.runtime,
                        locations.has_versions,
                    ),
                ),
                ("src/lib.rs".into(), types_crate(&types, &traits)?),
            ]),
            name: types_package.clone(),
        },
        connectors: {
            let name = suffixed(&connectors_crate_name(input.name), input.suffix);
            GeneratedCrate {
                files: BTreeMap::from([
                    (
                        "Cargo.toml".into(),
                        connectors_manifest(&name, &types_package, &types_name, locations),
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
pub fn placeholder_crate(name: &str, runtime: &Path, has_versions: bool) -> GeneratedCrate {
    let code = "compile_error!(\"run `baml check` in this project first\");\n";
    GeneratedCrate {
        name: name.to_owned(),
        files: [
            ("src/lib.rs".into(), format!("{DO_NOT_EDIT}{code}")),
            (
                "Cargo.toml".into(),
                types_manifest(name, name, runtime, has_versions),
            ),
        ]
        .into(),
    }
}

/// A path as a string in a TOML file, with its quotes.
fn toml_path(path: &Path) -> toml::Value {
    slashes(path).into()
}

/// `lib` is what Rust code calls the crate `name`.
fn types_manifest(name: &str, lib: &str, runtime: &Path, has_versions: bool) -> String {
    let runtime = toml_path(runtime);
    let lib = lib_name(name, lib);
    let versions = if has_versions {
        format!("{VERSIONS_CRATE} = {{ path = \"../../versions\", optional = true }}\n")
    } else {
        String::new()
    };
    format!(
        "# Written by baml. Your changes would be lost.\n\
         [package]\n\
         name = \"{name}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [lib]\n\
         {lib}doctest = false\n\
         test = false\n\
         \n\
         [lints]\n\
         \n\
         [features]\n\
         {STRICT_FEATURE} = []\n\
         serde = [\"baml_native_rt/serde\"]\n\
         \n\
         [dependencies]\n\
         baml_native_rt = {{ path = {runtime}, features = [\"tokio\"] }}\n\
         {versions}"
    )
}

/// The line for `[lib]` in a crate that Rust code calls something else.
fn lib_name(name: &str, lib: &str) -> String {
    if name == lib {
        return String::new();
    }
    format!("name = \"{}\"\n", lib.replace('-', "_"))
}

fn connectors_manifest(
    name: &str,
    types_package: &str,
    types_name: &str,
    locations: &Locations,
) -> String {
    let package = if types_package == types_name {
        String::new()
    } else {
        format!("package = \"{types_package}\", ")
    };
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
         {types_name} = {{ {package}path = {} }}\n\
         {USER_CRATE} = {{ package = \"{}\", path = {} }}\n",
        toml_path(&locations.types_crate),
        locations.user_crate_name,
        toml_path(&locations.user_crate),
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
    if let Some(path) = types.items.keys().chain(traits.keys()).find(is_primitive) {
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

        /// The object of one of this package's Rust classes.
        // Full paths: a dependency can be called `RustObject`.
        pub fn rust_object<T: glue::RustClass<#impls::__Pkg>>(
            value: ::std::sync::Arc<T>,
        ) -> ::baml_native_rt::api::RustObject {
            ::baml_native_rt::api::RustObject::from_class::<#impls::__Pkg, T>(value)
        }

        #throws
        #data

        /// What you implement: one trait per namespace, and one per class with
        /// Rust methods.
        pub mod #impls {
            #implemented
            #(#class_objects)*

            /// Stands for this package in the traits of its Rust classes, so
            /// that the classes of two packages can be used in one crate. In
            /// this module, because a dependency can be called anything that
            /// is not reserved.
            #[doc(hidden)]
            pub struct __Pkg;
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
                    "        impl $crate::glue::RustClass<$crate::{TRAITS_MODULE}::__Pkg> for <$package as {}>::{class_name} {{\n            \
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

#[cfg(test)]
mod tests {
    use baml_base::{RustDirectives, RustPayloadKind};
    use baml_bcu::{
        ExportedClassBody, ExportedFieldAttrs, ExternalCallTarget, ExternalLinkability,
        mir::{RuntimeSignature, TyTemplate},
    };

    use super::{
        types::{ExportedFunction, ExportedType},
        *,
    };

    type Ty = baml_type::Ty<TypeName>;

    const OWN: PackageId = PackageId(0);

    /// `a.b.C` in the package itself, without the `root`.
    fn head(path: &str) -> TypeName {
        let mut names: Vec<Name> = path.split('.').map(Name::new).collect();
        let name = names.pop().unwrap();
        TypeName::qualified(OWN, names, name)
    }

    fn class(body: ExportedClassBody<TypeName>) -> ExportedType {
        let crossing = match &body {
            ExportedClassBody::Fields(_) => baml_type::ClassCrossing::Fields,
            ExportedClassBody::RustType(kind) => baml_type::ClassCrossing::of_kind(*kind),
        };
        ExportedType::Class {
            qtn: head("Class"),
            docstring: None,
            body,
            methods: Vec::new(),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: false,
            crossing,
            json_omit_nulls: false,
        }
    }

    fn rust_class() -> ExportedType {
        class(ExportedClassBody::RustType(RustPayloadKind::Foreign))
    }

    fn class_with_field(ty: Ty) -> ExportedType {
        let field = (Name::new("value"), ty, ExportedFieldAttrs::default());
        class(ExportedClassBody::Fields(vec![field]))
    }

    fn alias(resolved: Ty) -> ExportedType {
        ExportedType::TypeAlias {
            qtn: head("Alias"),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            resolved,
        }
    }

    /// A Rust function without parameters.
    fn function(name: &str, return_type: Ty) -> ExportedFunction {
        ExportedFunction {
            name: Name::new(name),
            docstring: None,
            params: Vec::new(),
            return_type,
            callable_throws: Ty::Never,
            default_throws: Ty::Never,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            builtin_kind: None,
            target: ExternalCallTarget::Free {
                function: head(name),
            },
            linkability: ExternalLinkability::Linkable,
            is_language_internal: false,
            is_tagged_template_tag: false,
            unknown_throws_param: None,
            inline: None,
            origin: baml_bcu::mir::FunctionOrigin::UserDefined,
        }
    }

    fn package<const N: usize>(types: [(&str, ExportedType); N]) -> PackageInterface {
        let mut interface = PackageInterface::default();
        for (path, ty) in types {
            let head = head(path);
            let namespace = interface.types.entry(head.namespace().clone());
            namespace.or_default().insert(head.name().clone(), ty);
        }
        interface
    }

    fn add_functions<const N: usize>(
        interface: &mut PackageInterface,
        functions: [ExportedFunction; N],
    ) {
        let functions = functions.map(|function| (function.name.clone(), function));
        interface.functions.insert(Vec::new(), functions.into());
    }

    /// Every function in `interface` is a Rust function.
    fn generate(
        interface: &PackageInterface,
        runtime: &str,
    ) -> Result<GeneratedPackage, PackageError> {
        let meta = RustFnMeta {
            crate_name: None,
            directives: RustDirectives::NONE,
        };
        let signature = RuntimeSignature {
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            return_type: TyTemplate::Unknown,
            throws_type: TyTemplate::Never,
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: String::new(),
        };
        let function = |namespace: &Vec<Name>, class: Option<&Name>, name: &Name| RustFunction {
            namespace: namespace.clone(),
            class: class.cloned(),
            name: name.clone(),
            meta: &meta,
            signature: &signature,
        };
        let mut functions = Vec::new();
        for (namespace, declared) in &interface.functions {
            functions.extend(declared.keys().map(|name| function(namespace, None, name)));
        }
        for (namespace, declared) in &interface.types {
            for (class, ty) in declared {
                if let ExportedType::Class { methods, .. } = ty {
                    let methods = methods.iter();
                    functions.extend(methods.map(|m| function(namespace, Some(class), &m.name)));
                }
            }
        }
        let own = VisiblePackage {
            module: Some("root".into()),
            symbol_id: "test".into(),
            interface,
            is_baml: false,
        };
        let input = PackageInput {
            name: "test",
            suffix: None,
            own: OWN,
            packages: [(OWN, own)].into(),
            functions,
        };
        let locations = Locations {
            runtime: runtime.into(),
            user_crate: runtime.into(),
            user_crate_name: "test".into(),
            types_crate: runtime.into(),
            has_versions: false,
        };
        generate_package(&input, &locations)
    }

    #[test]
    fn starter_structs_have_names_of_their_own() {
        let mut interface = package([
            ("Session", rust_class()),
            ("i64", rust_class()),
            ("a_b.C", rust_class()),
            ("a.b.C", rust_class()),
        ]);
        add_functions(&mut interface, [function("count", Ty::Int)]);
        let starter = generate(&interface, "").unwrap().starter;
        let (_, code) = starter.split_once(mod_lines::EMPTY).unwrap();
        let expected = r#"
pub struct Session;

pub struct RootI64;

pub struct RootABC;

pub struct RootABC_;

impl impls::root::Namespace for Package {
    type Session = Session;
    type i64 = RootI64;

    fn count() -> i64 {
        baml_todo!("root.count")
    }
}

impl impls::root::a::b::Namespace for Package {
    type C = RootABC;
}

impl impls::root::a_b::Namespace for Package {
    type C = RootABC_;
}
"#;
        assert_eq!(code, expected);
    }

    #[test]
    fn a_result_without_arguments_to_refer_to() {
        let mut interface = package([("Hook", class_with_field(Ty::Unknown))]);
        let hook = Ty::Class(head("Hook"), [].into());
        add_functions(&mut interface, [function("hook", hook)]);
        let starter = generate(&interface, "").unwrap().starter;
        assert!(
            starter.contains("fn hook() -> Ref<'static, Hook> {"),
            "{starter}"
        );
    }

    #[test]
    fn a_trait_cannot_be_named_like_a_primitive() {
        let mut ty = rust_class();
        if let ExportedType::Class { methods, .. } = &mut ty {
            methods.push(function("id", Ty::Int));
        }
        assert_eq!(
            generate(&package([("i64", ty)]), "").unwrap_err(),
            PackageError::NamedLikePrimitive("root.i64".into())
        );
    }

    #[test]
    fn field_accessors_avoid_the_names_of_namespaces() {
        let interface = package([
            ("A", class_with_field(Ty::Int)),
            ("AFields.inner.B", class_with_field(Ty::Int)),
        ]);
        let types = generate(&interface, "").unwrap().types;
        let code = &types.files[Path::new("src/lib.rs")];
        for name in ["struct AFields_<", "struct AFieldsMut<", "mod AFields {"] {
            assert!(code.contains(name), "{name} in\n{code}");
        }
    }

    #[test]
    fn aliases_that_share_others_are_looked_at_once() {
        let mut interface = package([("A0", alias(Ty::Int)), ("A1", alias(Ty::String))]);
        let alias_of = |number: u32| Ty::TypeAlias(head(&format!("A{number}")));
        for number in 2..80 {
            let union = Ty::Union([alias_of(number - 1), alias_of(number - 2)].into());
            let name = Name::new(format!("A{number}"));
            interface.types[0].insert(name, alias(union));
        }
        let types = generate(&interface, "").unwrap().types;
        let code = &types.files[Path::new("src/lib.rs")];
        let last = "pub enum A79 {\n        String(crate::BamlStr),\n        Int(i64),\n    }";
        assert!(code.contains(last), "{code}");
    }

    #[test]
    fn a_type_of_exponential_size_is_opaque() {
        let mut interface = package([("A0", alias(Ty::Int))]);
        let alias_of = |number: u32| Ty::TypeAlias(head(&format!("A{number}")));
        for number in 1..60 {
            let tuple = Ty::Tuple([alias_of(number - 1), alias_of(number - 1)].into());
            let name = Name::new(format!("A{number}"));
            interface.types[0].insert(name, alias(tuple));
        }
        let functions = [
            function("big", alias_of(59)),
            function("small", alias_of(2)),
        ];
        add_functions(&mut interface, functions);
        let starter = generate(&interface, "").unwrap().starter;
        assert!(
            starter.contains("fn big() -> Ref<'static, Any> {"),
            "{starter}"
        );
        assert!(
            starter.contains("fn small() -> ((i64, i64), (i64, i64)) {"),
            "{starter}"
        );
    }

    #[test]
    fn paths_are_escaped_in_cargo_files() {
        let path = r#"/a "quoted" folder/with\backslash"#;
        let package = generate(&package([]), path).unwrap();
        let dependencies = [
            (&package.types, "baml_native_rt"),
            (&package.connectors, "baml_test"),
            (&package.connectors, USER_CRATE),
        ];
        for (generated, name) in dependencies {
            let manifest: toml::Table = generated.files[Path::new("Cargo.toml")].parse().unwrap();
            let written = manifest["dependencies"][name]["path"].as_str();
            assert_eq!(written, Some(&*slashes(Path::new(path))));
        }
    }
}
