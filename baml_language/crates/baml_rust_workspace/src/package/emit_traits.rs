//! Writes the traits that people implement, and the starter code for them.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use super::{
    plan::{Function, Mode, NAMESPACE_TRAIT, Owner, Trait, Traits},
    syntax::{Form, Paths, Syntax},
    types::{ItemPath, RustTy},
};
use crate::ident::rust_ident;

/// The module of the generated crate that has the traits.
pub(super) const TRAITS_MODULE: &str = "impls";

/// Writes the signatures of one trait.
struct Signatures<'a> {
    syntax: &'a Syntax<'a>,
    /// The Rust classes that the trait has a `type` line for.
    classes: Vec<(Ident, &'a ItemPath)>,
    /// The Rust class that `Self` is.
    this: Option<&'a ItemPath>,
}

/// Each Rust class that a trait has to name, with the name of its `type` line.
///
/// `Package` has a line for a class in every trait that mentions it, and
/// `link!` checks that they agree.
pub(super) fn associated_types<'t>(
    path: &'t ItemPath,
    item: &'t Trait,
) -> Vec<(Ident, &'t ItemPath)> {
    let mut classes: Vec<&ItemPath> = Vec::new();
    if let Owner::Namespace { classes: own } = &item.owner {
        classes.extend(own);
    }
    for function in &item.functions {
        for (_, ty) in &function.params {
            mentioned_classes(ty, &mut classes);
        }
        mentioned_classes(&function.ret, &mut classes);
    }
    let mut named: Vec<(Ident, &ItemPath)> = Vec::new();
    for class in classes {
        let is_self = item.owner == Owner::RustClass && class == path;
        if is_self || named.iter().any(|(_, other)| *other == class) {
            continue;
        }
        let mut name = rust_ident(&class.name);
        while named.iter().any(|(other, _)| *other == name) {
            name = format_ident!("{name}_");
        }
        named.push((name, class));
    }
    named
}

/// The Rust classes whose struct a signature with `ty` names.
fn mentioned_classes<'t>(ty: &'t RustTy, out: &mut Vec<&'t ItemPath>) {
    match ty {
        RustTy::RustClass {
            path,
            nameable: true,
        } => out.push(path),
        RustTy::Option(inner) => mentioned_classes(inner, out),
        RustTy::Tuple(items) => items.iter().for_each(|item| mentioned_classes(item, out)),
        _ => {}
    }
}

/// `crate::impls::root::User`, where `krate` is the generated crate.
pub(super) fn trait_path(krate: &TokenStream, path: &ItemPath) -> TokenStream {
    let root = rust_ident(TRAITS_MODULE);
    let modules = path.modules.iter().map(|module| rust_ident(module));
    let name = rust_ident(&path.name);
    quote!(#krate::#root::#(#modules::)*#name)
}

pub(super) fn emit_trait(
    syntax: &Syntax<'_>,
    traits: &Traits,
    path: &ItemPath,
    item: &Trait,
) -> TokenStream {
    let name = rust_ident(&path.name);
    let classes = associated_types(path, item);
    let signatures = Signatures {
        syntax,
        classes: classes.clone(),
        this: (item.owner == Owner::RustClass).then_some(path),
    };
    let functions = item.functions.iter().map(|function| {
        let signature = signatures.declared(function);
        let doc = format!(" `{}`", function.path);
        quote! {
            #[doc = #doc]
            #signature;
        }
    });
    let types = classes.iter().map(|(name, class)| {
        let doc = format!(" The struct behind the Rust class `{}`.", class.dotted());
        // A class without methods has no trait of its own.
        let methods = traits.contains_key(*class).then(|| {
            let methods = trait_path(&quote!(crate), class);
            quote!(+ #methods)
        });
        quote! {
            #[doc = #doc]
            type #name: crate::glue::RustClass #methods;
        }
    });
    let relative = format!(
        "{TRAITS_MODULE}::{}::{}",
        path.modules.join("::"),
        path.name
    );
    let (doc, message, note, parent) = match &item.owner {
        Owner::Namespace { .. } => {
            let namespace = path.modules.join(".");
            (
                format!(" The functions and Rust classes of `{namespace}`."),
                format!("the Rust code of `{namespace}` is missing"),
                format!("needs `impl {relative} for {{Self}}`"),
                quote!(),
            )
        }
        Owner::Class => (
            format!(" The Rust methods of `{}`.", path.dotted()),
            format!("the Rust methods of `{}` are missing", path.dotted()),
            format!("needs `impl {relative} for {{Self}}`"),
            quote!(),
        ),
        Owner::RustClass => (
            format!(" The methods of the Rust class `{}`.", path.dotted()),
            format!(
                "`{{Self}}` does not have the methods of `{}`",
                path.dotted()
            ),
            format!("needs `impl {relative} for {{Self}}`"),
            quote!(: ::std::marker::Sized + ::std::marker::Send + ::std::marker::Sync + 'static),
        ),
    };
    quote! {
        #[doc = #doc]
        #[diagnostic::on_unimplemented(message = #message, note = #note)]
        pub trait #name #parent {
            #(#types)*
            #(#functions)*
        }
    }
}

impl Signatures<'_> {
    /// The signature in the trait, which accepts every way to return a value.
    fn declared(&self, function: &Function) -> TokenStream {
        let ret = self.result(function, |ty| {
            if ty.has_objects() || matches!(ty, RustTy::Tuple(_)) {
                let name = self.syntax.ty(ty, Form::Name);
                let into = self.syntax.api("IntoBaml");
                quote!(impl #into<#name>)
            } else {
                self.plain(ty, Form::Owned)
            }
        });
        let returns_ref = function.ret.has_objects() && function.takes_objects();
        let head = self.head(function, &quote!(fn), returns_ref);
        let throws = self.syntax.throws(&function.throws);
        if function.mode == Mode::Async {
            return quote! {
                #head -> impl ::std::future::Future<
                    Output = ::std::result::Result<#ret, #throws>
                > + ::std::marker::Send
            };
        }
        quote!(#head -> #ret)
    }

    /// The same as people write it, with one way to return the value.
    fn written(&self, function: &Function) -> TokenStream {
        let form = match function.mode {
            _ if function.ret.is_held_by_rust(self.syntax.types) => Form::Owned,
            Mode::Plain => Form::Read("a"),
            Mode::Writes | Mode::Async => Form::Held("s"),
        };
        let returns_ref =
            form == Form::Read("a") && function.ret.has_objects() && function.takes_objects();
        let ret = self.result(function, |ty| self.plain(ty, form));
        if function.mode == Mode::Async {
            let head = self.head(function, &quote!(async fn), false);
            let throws = self.syntax.throws(&function.throws);
            return quote!(#head -> Result<#ret, #throws>);
        }
        let head = self.head(function, &quote!(fn), returns_ref);
        if function.ret == RustTy::Null && function.throws == RustTy::Never {
            return head;
        }
        quote!(#head -> #ret)
    }

    /// The return type of a function that is not async.
    fn result(&self, function: &Function, ret: impl Fn(&RustTy) -> TokenStream) -> TokenStream {
        let ret = ret(&function.ret);
        if function.throws == RustTy::Never || function.mode == Mode::Async {
            return ret;
        }
        let result = self.syntax.std("result", "Result");
        let throws = self.syntax.throws(&function.throws);
        quote!(#result<#ret, #throws>)
    }

    /// Everything before the `->`. `returns_ref` names the lifetime of the
    /// arguments, so that the result can refer to them.
    fn head(&self, function: &Function, keyword: &TokenStream, returns_ref: bool) -> TokenStream {
        let name = rust_ident(&function.name);
        let has_baml = function.mode != Mode::Plain;
        let lifetime = match (has_baml, returns_ref) {
            (true, _) => quote!(<'s>),
            (false, true) => quote!(<'a>),
            (false, false) => quote!(),
        };
        let form = match (has_baml, returns_ref) {
            (true, _) => Form::Held("s"),
            (false, true) => Form::Read("a"),
            (false, false) => Form::Read("_"),
        };
        let this = function.has_self.then(|| {
            let arc = self.arc();
            quote!(self: #arc<Self>,)
        });
        let baml = match function.mode {
            Mode::Plain => quote!(),
            Mode::Writes => {
                let baml = self.syntax.api("Baml");
                quote!(baml: &mut #baml<'s>,)
            }
            Mode::Async => {
                let baml = self.syntax.api("AsyncBaml");
                quote!(baml: &mut #baml<'s>,)
            }
        };
        let types = function.type_params.iter().map(|(_, name)| {
            let name = rust_ident(name);
            let ty = self.syntax.api("Type");
            let lifetime = match (has_baml, returns_ref) {
                (true, _) => quote!('s),
                (false, true) => quote!('a),
                (false, false) => quote!('_),
            };
            quote!(#name: #ty<#lifetime>,)
        });
        let params = function.params.iter().map(|(name, ty)| {
            let name = rust_ident(name);
            let ty = self.plain(ty, form);
            quote!(#name: #ty,)
        });
        quote!(#keyword #name #lifetime(#this #baml #(#types)* #(#params)*))
    }

    /// A type in a signature, where the package's own Rust classes have a name.
    fn plain(&self, ty: &RustTy, form: Form<'_>) -> TokenStream {
        match ty {
            RustTy::RustClass {
                path,
                nameable: true,
            } => {
                let arc = self.arc();
                let class = self.class(path);
                quote!(#arc<#class>)
            }
            RustTy::Option(inner) => {
                let option = self.syntax.std("option", "Option");
                let inner = self.plain(inner, form);
                quote!(#option<#inner>)
            }
            RustTy::Tuple(items) => {
                let items = items.iter().map(|item| self.plain(item, form));
                quote!((#(#items,)*))
            }
            ty => self.syntax.ty(ty, form),
        }
    }

    fn arc(&self) -> TokenStream {
        match &self.syntax.paths {
            Paths::Full(_) => quote!(::std::sync::Arc),
            Paths::Short(uses) => {
                uses.borrow_mut().insert("Arc".to_owned());
                quote!(Arc)
            }
        }
    }

    fn class(&self, path: &ItemPath) -> TokenStream {
        if self.this == Some(path) {
            return quote!(Self);
        }
        let (name, _) = self
            .classes
            .iter()
            .find(|(_, class)| *class == path)
            .expect("the trait has a line for every class it mentions");
        match self.syntax.paths {
            Paths::Full(_) => quote!(Self::#name),
            Paths::Short(_) => {
                let name = rust_ident(&path.name);
                quote!(#name)
            }
        }
    }
}

/// One `impl` block with a `baml_todo!` in each function, for people to fill in.
pub(super) fn starter_impl(
    syntax: &Syntax<'_>,
    path: &ItemPath,
    item: &Trait,
    package: &Ident,
) -> TokenStream {
    let classes = associated_types(path, item);
    let signatures = Signatures {
        syntax,
        classes: classes.clone(),
        this: (item.owner == Owner::RustClass).then_some(path),
    };
    let types = classes.iter().map(|(name, class)| {
        let class = rust_ident(&class.name);
        quote!(type #name = #class;)
    });
    let functions = item.functions.iter().map(|function| {
        let signature = signatures.written(function);
        let path = &function.path;
        quote!(#signature { baml_todo!(#path) })
    });
    let target = match item.owner {
        Owner::RustClass => rust_ident(&path.name),
        _ => package.clone(),
    };
    let root = rust_ident(TRAITS_MODULE);
    let modules = path.modules.iter().map(|module| rust_ident(module));
    let name = rust_ident(&path.name);
    quote! {
        impl #root::#(#modules::)*#name for #target {
            #(#types)*
            #(#functions)*
        }
    }
}

/// Whether there is something to write in the `impl` block of a trait.
pub(super) fn has_items(path: &ItemPath, item: &Trait) -> bool {
    let is_root = path.name == NAMESPACE_TRAIT && path.modules.len() == 1;
    is_root || !item.functions.is_empty() || !associated_types(path, item).is_empty()
}
