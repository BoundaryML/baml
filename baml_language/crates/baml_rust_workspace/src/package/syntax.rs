//! Writes a [`RustTy`] as Rust code.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    emit_traits::TRAITS_MODULE,
    plan::unique,
    types::{Item, ItemPath, RustTy, Types},
};
use crate::ident::{rust_ident, to_pascal_case};

/// Names that code for a package is likely to use for something else.
const COMMON_NAMES: &[&str] = &[
    "Any",
    "AnyError",
    "Arc",
    "Array",
    "AsyncBaml",
    "Baml",
    "BamlBytes",
    "BamlPackage",
    "BamlStr",
    "BigInt",
    "Box",
    "Bytes",
    "Clone",
    "Copy",
    "Default",
    "Drop",
    "Err",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "Func",
    "Handle",
    "Into",
    "Iterator",
    "Json",
    "LoopComplete",
    "LoopContext",
    "MainThreadError",
    "Map",
    "None",
    "Ok",
    "Option",
    "OsThread",
    "OsThreadBuilder",
    "Package",
    "Panic",
    "Pinned",
    "Ref",
    "RefMut",
    "Result",
    "RustObject",
    "Send",
    "Sized",
    "Some",
    "Str",
    "String",
    "Sync",
    "ThreadError",
    "Throws",
    "ToString",
    "Type",
    "Vec",
    "bool",
    "f64",
    "i64",
    "impls",
];

/// How a value of the type is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form<'l> {
    /// The type that stands for the BAML type, such as `Array<User>`.
    Name,
    /// A field or item that is read in place: `Ref<'a, User>`.
    Field(&'l str),
    /// An argument of a function without `baml`. Like a field, but strings are
    /// `BamlStr`.
    Read(&'l str),
    /// An argument of a function with `baml`: `Handle<'s, User>`.
    Held(&'l str),
    /// What a list, map, field or `new` takes: `&Handle<'_, User>`.
    Given,
    /// A plain Rust value: `User`.
    Owned,
}

/// Whether paths are complete or shortened by `use` lines.
pub(super) enum Paths {
    /// `crate::root::User`, so that no name of the package can get in the way.
    /// Holds what stands for the generated crate.
    Full(TokenStream),
    /// `User`, for code that people edit. Collects what the `use` lines need.
    Short(RefCell<BTreeSet<String>>),
}

pub(super) struct Syntax<'a> {
    pub(super) types: &'a Types<'a>,
    pub(super) paths: Paths,
    /// What the starter code calls the struct of each Rust class. Empty for
    /// complete paths.
    structs: BTreeMap<&'a ItemPath, Ident>,
}

impl<'a> Syntax<'a> {
    pub(super) fn full(types: &'a Types<'a>, krate: TokenStream) -> Self {
        Self {
            types,
            paths: Paths::Full(krate),
            structs: BTreeMap::new(),
        }
    }

    pub(super) fn short(types: &'a Types<'a>) -> Self {
        Self {
            types,
            paths: Paths::Short(RefCell::default()),
            structs: struct_names(types),
        }
    }

    /// A name that `baml_native_rt` exports and the generated crate re-exports.
    pub(super) fn api(&self, name: &str) -> TokenStream {
        let ident = rust_ident(name);
        match &self.paths {
            Paths::Full(krate) => quote!(#krate::#ident),
            Paths::Short(uses) => {
                uses.borrow_mut().insert(name.to_owned());
                quote!(#ident)
            }
        }
    }

    /// A name of Rust's standard library.
    pub(super) fn std(&self, module: &str, name: &str) -> TokenStream {
        let (module, name) = (rust_ident(module), rust_ident(name));
        match self.paths {
            Paths::Full(_) => quote!(::std::#module::#name),
            Paths::Short(_) => quote!(#name),
        }
    }

    pub(super) fn item(&self, path: &ItemPath) -> TokenStream {
        let name = rust_ident(&path.name);
        match &self.paths {
            Paths::Full(krate) => {
                let modules = path.modules.iter().map(|module| rust_ident(module));
                quote!(#krate::#(#modules::)*#name)
            }
            Paths::Short(uses) => {
                let modules = path.modules.iter().map(|module| rust_ident(module));
                if self.is_ambiguous(path) {
                    uses.borrow_mut()
                        .insert(rust_ident(&path.modules[0]).to_string());
                    quote!(#(#modules::)*#name)
                } else {
                    let import = quote!(#(#modules::)*#name).to_string().replace(' ', "");
                    uses.borrow_mut().insert(import);
                    quote!(#name)
                }
            }
        }
    }

    /// What the starter code calls the struct of a Rust class.
    pub(super) fn struct_name(&self, class: &ItemPath) -> Ident {
        self.structs[class].clone()
    }

    /// Whether the last part of the path could also mean something else.
    fn is_ambiguous(&self, path: &ItemPath) -> bool {
        let mut items = self.types.items.keys();
        COMMON_NAMES.contains(&path.name.as_str())
            || self.types.rust_classes_named(&path.name) > 0
            || items.any(|other| other != path && other.name == path.name)
    }

    pub(super) fn ty(&self, ty: &RustTy, form: Form<'_>) -> TokenStream {
        let object = |name: TokenStream| self.object(&name, form);
        match ty {
            RustTy::Int => quote!(i64),
            RustTy::Float => quote!(f64),
            RustTy::Bool => quote!(bool),
            RustTy::Null => quote!(()),
            RustTy::Never => quote!(!),
            RustTy::BigInt => self.api("BigInt"),
            RustTy::OsThread => self.api("OsThread"),
            RustTy::Str => match form {
                Form::Name => self.api("Str"),
                Form::Field(_) => object(self.api("Str")),
                _ => self.api("BamlStr"),
            },
            RustTy::Bytes => match form {
                Form::Name => self.api("Bytes"),
                _ => self.api("BamlBytes"),
            },
            // What returns the struct of the package's own class: `Arc<T>`
            // becomes BAML through the package's marker.
            RustTy::RustClass { nameable: true, .. } if form == Form::Name => match &self.paths {
                Paths::Full(krate) => {
                    let impls = rust_ident(TRAITS_MODULE);
                    quote!(#krate::glue::OwnRustObject<#krate::#impls::__Pkg>)
                }
                Paths::Short(_) => self.api("RustObject"),
            },
            RustTy::RustClass { .. } => self.api("RustObject"),
            RustTy::Json => object(self.api("Json")),
            RustTy::Any => object(self.api("Any")),
            RustTy::Class(path) => object(self.item(path)),
            RustTy::Enum(path) => self.item(path),
            RustTy::Union(path) => self.union(path, form),
            RustTy::List(item) => {
                if form == Form::Owned {
                    let vec = self.std("vec", "Vec");
                    let item = self.ty(item, form);
                    return quote!(#vec<#item>);
                }
                let array = self.api("Array");
                let item = self.ty(item, Form::Name);
                object(quote!(#array<#item>))
            }
            RustTy::Map(key, value) => {
                if form == Form::Owned {
                    let vec = self.std("vec", "Vec");
                    let (key, value) = (self.ty(key, form), self.ty(value, form));
                    return quote!(#vec<(#key, #value)>);
                }
                let map = self.api("Map");
                let (key, value) = (self.ty(key, Form::Name), self.ty(value, Form::Name));
                object(quote!(#map<#key, #value>))
            }
            RustTy::Tuple(items) => {
                let items = items.iter().map(|item| self.ty(item, form));
                quote!((#(#items,)*))
            }
            RustTy::Option(inner) => {
                let option = self.std("option", "Option");
                let inner = self.ty(inner, form);
                quote!(#option<#inner>)
            }
            RustTy::Func {
                params,
                ret,
                throws,
            } => {
                let func = self.api("Func");
                let params = params.iter().map(|param| self.ty(param, Form::Name));
                let ret = self.ty(ret, Form::Name);
                let error = (**throws != RustTy::Never).then(|| {
                    let error = self.error(throws);
                    quote!(, #error)
                });
                object(quote!(#func<(#(#params,)*), #ret #error>))
            }
        }
    }

    /// The type of a field in the struct of `class`. A value that can contain
    /// the class again is boxed, because the struct would have no finite size.
    pub(super) fn owned_field(&self, class: &ItemPath, ty: &RustTy) -> TokenStream {
        match ty {
            RustTy::Class(path) | RustTy::Union(path) if self.types.stores(path, class) => {
                let boxed = self.std("boxed", "Box");
                let inner = self.ty(ty, Form::Owned);
                quote!(#boxed<#inner>)
            }
            RustTy::Option(inner) => {
                let option = self.std("option", "Option");
                let inner = self.owned_field(class, inner);
                quote!(#option<#inner>)
            }
            RustTy::Tuple(items) => {
                let items = items.iter().map(|item| self.owned_field(class, item));
                quote!((#(#items,)*))
            }
            _ => self.ty(ty, Form::Owned),
        }
    }

    /// The type of an error, inside `Throws` or `Func`.
    pub(super) fn error(&self, ty: &RustTy) -> TokenStream {
        if self.types.is_throwable(ty) {
            self.ty(ty, Form::Owned)
        } else {
            self.api("AnyError")
        }
    }

    /// The type of an error for the runtime, where `!` is written out.
    pub(super) fn error_or_never(&self, ty: &RustTy) -> TokenStream {
        match ty {
            RustTy::Never => quote!(!),
            ty => self.error(ty),
        }
    }

    /// `Throws<AuthError>`, or `Throws` for a function that only panics.
    pub(super) fn throws(&self, ty: &RustTy) -> TokenStream {
        let throws = self.api("Throws");
        match ty {
            RustTy::Never => throws,
            _ => {
                let error = self.error(ty);
                quote!(#throws<#error>)
            }
        }
    }

    fn object(&self, name: &TokenStream, form: Form<'_>) -> TokenStream {
        match form {
            Form::Name | Form::Owned => name.clone(),
            Form::Field(lifetime) | Form::Read(lifetime) => {
                let (object, lifetime) = (self.api("Ref"), lifetime_token(lifetime));
                quote!(#object<#lifetime, #name>)
            }
            Form::Held(lifetime) => {
                let (object, lifetime) = (self.api("Handle"), lifetime_token(lifetime));
                quote!(#object<#lifetime, #name>)
            }
            Form::Given => {
                let object = self.api("Handle");
                quote!(&#object<'_, #name>)
            }
        }
    }

    fn union(&self, path: &ItemPath, form: Form<'_>) -> TokenStream {
        let name = self.item(path);
        if matches!(form, Form::Name | Form::Owned) {
            return name;
        }
        let Some(Item::Union(union)) = self.types.items.get(path) else {
            unreachable!("the type of a union has an item");
        };
        let objects = union.objects().map(|(_, ty)| self.ty(ty, form));
        quote!(#name<#(#objects),*>)
    }
}

/// The name of each Rust class, or a longer one if it could also mean something
/// else.
fn struct_names<'t>(types: &'t Types<'_>) -> BTreeMap<&'t ItemPath, Ident> {
    let paths = types.items.keys().chain(types.rust_classes());
    let mut used: BTreeSet<String> = paths.map(|path| path.name.clone()).collect();
    types
        .rust_classes()
        .map(|class| {
            let name = &class.name;
            if !COMMON_NAMES.contains(&name.as_str()) && types.rust_classes_named(name) == 1 {
                return (class, rust_ident(name));
            }
            let parts = class.modules.iter().chain([name]);
            let longer = parts.map(|part| to_pascal_case(part)).collect();
            (class, rust_ident(&unique(longer, &mut used)))
        })
        .collect()
}

fn lifetime_token(name: &str) -> TokenStream {
    let lifetime = syn::Lifetime::new(&format!("'{name}"), proc_macro2::Span::call_site());
    quote!(#lifetime)
}
