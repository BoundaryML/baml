//! Writes the structs and enums that stand for the BAML types, and `Throws`.

use std::collections::BTreeSet;

use proc_macro2::{Ident, Literal, TokenStream};
use quote::{format_ident, quote};

use super::{
    plan::unique,
    syntax::{Form, Syntax},
    types::{ClassItem, EnumItem, Item, ItemPath, RustTy, UnionItem, VariantTy},
};
use crate::ident::rust_ident;

/// Names that a `Ref` or `RefMut` of a class already has, so a field accessor
/// with this name could not be called.
const TAKEN_BY_REF: &[&str] = &[
    "clone",
    "clone_from",
    "field",
    "into",
    "into_any",
    "read",
    "to_owned",
    "try_into",
];

pub(super) fn item(syntax: &Syntax<'_>, path: &ItemPath, item: &Item) -> TokenStream {
    match item {
        Item::Class(class) => emit_class(syntax, path, class),
        Item::Enum(item) => emit_enum(path, item),
        Item::Union(union) => emit_union(syntax, path, union),
    }
}

// ── Classes ──────────────────────────────────────────────────────────────────

fn emit_class(syntax: &Syntax<'_>, path: &ItemPath, class: &ClassItem) -> TokenStream {
    let name = rust_ident(&path.name);
    let read = sibling(syntax, path, "Fields");
    let write = sibling(syntax, path, "FieldsMut");
    let symbol = format_ident!("{}", class.symbol);
    let is_exact = !class.is_generic;
    let doc = format!(" The class `{}`.", path.dotted());

    let mut used: BTreeSet<String> = TAKEN_BY_REF.iter().map(ToString::to_string).collect();
    let fields: Vec<Field<'_>> = class
        .fields
        .iter()
        .enumerate()
        .map(|(index, (name, ty))| Field {
            accessor: rust_ident(&unique(name.clone(), &mut used)),
            rust_name: rust_ident(name),
            index: Literal::usize_unsuffixed(index),
            name: syntax.ty(ty, Form::Name),
            ty,
        })
        .collect();

    let definition = if class.is_ownable {
        owned_class(syntax, path, &name, &doc, &fields)
    } else {
        let note = " Rust cannot hold all of its fields in a struct, so it has no value here.";
        quote! {
            #[doc = #doc]
            ///
            #[doc = #note]
            pub enum #name {}
        }
    };
    let getters = fields.iter().map(|field| {
        let Field {
            accessor,
            index,
            name,
            ty,
            ..
        } = field;
        let ty = syntax.ty(ty, Form::Field("a"));
        quote! {
            pub fn #accessor(&self) -> #ty {
                unsafe { self.0.field::<#name>(#index) }
            }
        }
    });
    let setters = fields.iter().map(|field| {
        let Field {
            accessor,
            index,
            name,
            ty,
            ..
        } = field;
        let setter = format_ident!("set_{}", accessor.to_string().trim_start_matches("r#"));
        let ty = syntax.ty(ty, Form::Given);
        quote! {
            pub fn #setter(&mut self, value: #ty) {
                unsafe { self.0.set_field::<#name>(#index, value) }
            }
        }
    });
    let read_doc = format!(" What a `Ref` to a `{}` can read.", path.dotted());
    let write_doc = format!(" What `baml.get_mut` can change in a `{}`.", path.dotted());
    let new = (!class.is_generic && !is_message_class(class))
        .then(|| constructor(syntax, &name, &fields));
    quote! {
        #definition
        #new

        #[doc = #read_doc]
        #[repr(transparent)]
        pub struct #read<'a>(crate::Ref<'a, #name>);

        impl<'a> #read<'a> {
            #(#getters)*
        }

        #[doc = #write_doc]
        #[repr(transparent)]
        pub struct #write<'b, 's>(crate::RefMut<'b, 's, #name>);

        impl #write<'_, '_> {
            #(#setters)*
        }

        crate::glue::class!(#name {
            read: #read,
            write: #write,
            exact: #is_exact,
            symbol: #symbol
        });
    }
}

struct Field<'t> {
    accessor: Ident,
    /// The field of the Rust struct.
    rust_name: Ident,
    index: Literal,
    /// The type that stands for the BAML type.
    name: TokenStream,
    ty: &'t RustTy,
}

fn owned_class(
    syntax: &Syntax<'_>,
    path: &ItemPath,
    name: &Ident,
    doc: &str,
    fields: &[Field<'_>],
) -> TokenStream {
    let declared = fields.iter().map(|Field { rust_name, ty, .. }| {
        let ty = syntax.owned_field(path, ty);
        quote!(pub #rust_name: #ty)
    });
    let described = fields.iter().map(
        |Field {
             rust_name,
             index,
             name,
             ..
         }| { quote!(#index #rust_name: #name,) },
    );
    let is_message = is_message(
        fields
            .iter()
            .map(|field| (field.rust_name.to_string(), field.ty)),
    );
    let message = is_message.then(|| quote!(crate::glue::message_class!(#name);));
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone)]
        pub struct #name {
            #(#declared,)*
        }

        crate::glue::owned_class!(#name { #(#described)* });
        #message
    }
}

/// `Report::new(baml, &user, score)`, for an object that contains existing ones.
fn constructor(syntax: &Syntax<'_>, name: &Ident, fields: &[Field<'_>]) -> TokenStream {
    let count = Literal::usize_unsuffixed(fields.len());
    let mut used = ["baml", "roots"].map(str::to_owned).into();
    let args: Vec<Ident> = fields
        .iter()
        .map(|Field { rust_name, .. }| {
            let name = rust_name.to_string();
            let arg = unique(name.clone(), &mut used);
            if arg == name {
                rust_name.clone()
            } else {
                format_ident!("{arg}")
            }
        })
        .collect();
    let params = fields.iter().zip(&args).map(|(Field { ty, .. }, arg)| {
        let ty = syntax.ty(ty, Form::Given);
        quote!(#arg: #ty)
    });
    let values = fields
        .iter()
        .zip(&args)
        .map(|(Field { name, .. }, arg)| quote!(.field::<#name>(#arg)));
    quote! {
        impl #name {
            /// Creates the object, with one argument per field.
            #[allow(clippy::too_many_arguments)]
            pub fn new<'s>(
                baml: &mut crate::Baml<'s>,
                #(#params,)*
            ) -> crate::Handle<'s, Self> {
                unsafe {
                    crate::glue::new_object(baml, |roots| {
                        let class = <Self as crate::glue::Class>::class();
                        crate::glue::Fields::<#count>::new(roots, class)
                            #(#values)*
                            .finish()
                    })
                }
            }
        }
    }
}

fn is_message_class(class: &ClassItem) -> bool {
    is_message(class.fields.iter().map(|(name, ty)| (name.clone(), ty)))
}

/// Whether the only field is `message: string`. Such a class gets another `new`.
fn is_message<'t>(mut fields: impl Iterator<Item = (String, &'t RustTy)>) -> bool {
    let is_message = fields
        .next()
        .is_some_and(|(name, ty)| name == "message" && *ty == RustTy::Str);
    is_message && fields.next().is_none()
}

/// A name for something next to `path` that BAML does not declare.
fn sibling(syntax: &Syntax<'_>, path: &ItemPath, suffix: &str) -> Ident {
    let mut sibling = ItemPath {
        modules: path.modules.clone(),
        name: format!("{}{suffix}", path.name),
    };
    while syntax.types.is_taken(&sibling) {
        sibling.name.push('_');
    }
    rust_ident(&sibling.name)
}

// ── Enums ────────────────────────────────────────────────────────────────────

fn emit_enum(path: &ItemPath, item: &EnumItem) -> TokenStream {
    let name = rust_ident(&path.name);
    let symbol = format_ident!("{}", item.symbol);
    let variants: Vec<Ident> = item.variants.iter().map(|name| rust_ident(name)).collect();
    let doc = format!(" The enum `{}`.", path.dotted());
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #name {
            #(#variants,)*
        }

        crate::glue::baml_enum!(#name { #(#variants,)* } symbol: #symbol);
    }
}

fn emit_union(syntax: &Syntax<'_>, path: &ItemPath, union: &UnionItem) -> TokenStream {
    let name = rust_ident(&path.name);
    let mut variants = Vec::new();
    let (mut objects, mut values, mut literals) = (Vec::new(), Vec::new(), Vec::new());
    let mut params = Vec::new();
    for (variant, ty) in &union.variants {
        let variant = rust_ident(variant);
        let literal = match ty {
            VariantTy::Str(text) => quote!(Str(#text)),
            VariantTy::Int(value) => {
                let value = Literal::i64_unsuffixed(*value);
                quote!(Int(#value))
            }
            VariantTy::Bool(value) => quote!(Bool(#value)),
            VariantTy::Value(ty) => {
                let matches = matcher(syntax, ty);
                let marker = syntax.ty(ty, Form::Name);
                if ty.has_objects() {
                    let default = if ty.is_held_by_rust(syntax.types) {
                        syntax.ty(ty, Form::Owned)
                    } else {
                        marker.clone()
                    };
                    params.push(quote!(#variant = #default));
                    variants.push(quote!(#variant(#variant)));
                    objects.push(quote!(#variant: #marker, #matches;));
                } else {
                    let rust = syntax.ty(ty, Form::Owned);
                    variants.push(quote!(#variant(#rust)));
                    values.push(quote!(#variant(#rust): #marker, #matches;));
                }
                continue;
            }
        };
        variants.push(quote!(#variant));
        literals.push(quote!(#variant = crate::glue::Literal::#literal;));
    }

    let derives = if objects.is_empty() && values.is_empty() {
        quote!(Debug, Clone, Copy, PartialEq, Eq, Hash)
    } else {
        quote!(Debug, Clone)
    };
    let is_owned = objects.is_empty() || union.is_ownable;
    let cast = union
        .can_be_cast_to(syntax.types)
        .then(|| quote!(crate::glue::union_cast!(#name);));
    let doc = format!(" The union `{}`.", path.dotted());
    quote! {
        #[doc = #doc]
        #[derive(#derives)]
        pub enum #name<#(#params),*> {
            #(#variants,)*
        }

        crate::glue::union!(#name {
            objects { #(#objects)* }
            values { #(#values)* }
            literals { #(#literals)* }
            owned: #is_owned
        });
        #cast
    }
}

/// A test for whether a value is of this type, among those that can be in a
/// union together.
fn matcher(syntax: &Syntax<'_>, ty: &RustTy) -> TokenStream {
    match ty {
        RustTy::List(_) => quote!(crate::glue::is_list),
        RustTy::Map(..) => quote!(crate::glue::is_map),
        RustTy::Tuple(items) => {
            let len = Literal::usize_unsuffixed(items.len());
            quote!(crate::glue::is_tuple::<#len>)
        }
        RustTy::RustClass { path, .. } => {
            let symbol = format_ident!("{}", syntax.types.symbol_of_rust_class(path));
            quote!(|raw| crate::glue::is_instance_of_class(raw, crate::glue::symbol!(#symbol)))
        }
        RustTy::Enum(path) | RustTy::Union(path)
            if matches!(syntax.types.items.get(path), Some(Item::Union(_))) =>
        {
            let name = syntax.ty(ty, Form::Name);
            quote!(<#name>::is_variant)
        }
        _ => {
            let name = syntax.ty(ty, Form::Name);
            quote!(<#name as crate::glue::Cast>::matches)
        }
    }
}

// ── Throws ───────────────────────────────────────────────────────────────────

/// `Throws`, and what `?` and `.into()` can turn into it.
pub(super) fn throws(syntax: &Syntax<'_>) -> TokenStream {
    let mut sets: Vec<ErrorSet<'_>> = Vec::new();
    for ty in &syntax.types.thrown {
        let set = ErrorSet::of(syntax, ty);
        for member in set.members.iter().map(|(_, ty)| ErrorSet::of(syntax, ty)) {
            push_new(&mut sets, member);
        }
        push_new(&mut sets, set);
    }

    let mut impls = Vec::new();
    let mut conversions = Vec::new();
    for to in &sets {
        let target = &to.ty;
        conversions.push(quote!(! => #target, |error| error;));
        for from in &sets {
            let Some(convert) = from.conversion(to) else {
                continue;
            };
            let source = &from.ty;
            let is_same = source.to_string() == target.to_string();
            if !is_same {
                conversions.push(quote!(#source => #target, |error| error.into();));
                impls.push(quote! {
                    impl ::core::convert::From<#source> for #target {
                        fn from(error: #source) -> Self {
                            #convert
                        }
                    }
                });
            }
            impls.push(quote! {
                impl ::core::convert::From<#source> for crate::Throws<#target> {
                    fn from(error: #source) -> Self {
                        Self::Error(error.into())
                    }
                }
            });
        }
    }
    quote! {
        /// Why a Rust function did not return.
        ///
        /// `?` and `.into()` make one from the errors that the function declares,
        /// and from every BAML panic, such as [`DivisionByZero`].
        #[derive(Debug)]
        pub enum Throws<E = !> {
            /// The error that the function declares.
            Error(E),
            Panic(Panic),
        }

        glue::throws!(Throws);
        glue::throws_error!(Throws: #(#conversions)*);
        #(#impls)*
    }
}

fn push_new<'t>(sets: &mut Vec<ErrorSet<'t>>, set: ErrorSet<'t>) {
    if !sets
        .iter()
        .any(|other| other.ty.to_string() == set.ty.to_string())
    {
        sets.push(set);
    }
}

/// What a function throws: one error, or the generated enum of several.
struct ErrorSet<'t> {
    error: &'t RustTy,
    ty: TokenStream,
    /// The variants of the enum. Empty if it is one error.
    members: Vec<(&'t str, &'t RustTy)>,
    /// Whether the enum has variants without a value.
    has_literals: bool,
    /// Whether Rust has a value for it. If not, `ty` is `AnyError`.
    is_throwable: bool,
}

impl<'t> ErrorSet<'t> {
    fn of(syntax: &Syntax<'t>, ty: &'t RustTy) -> Self {
        let union = match ty {
            RustTy::Union(path) | RustTy::Enum(path) if syntax.types.is_throwable(ty) => {
                match &syntax.types.items[path] {
                    Item::Union(union) => Some(union),
                    _ => None,
                }
            }
            _ => None,
        };
        Self {
            error: ty,
            ty: syntax.error(ty),
            members: union.map_or_else(Vec::new, |union| union.values().collect()),
            has_literals: union.is_some_and(|union| union.variants.len() > union.values().count()),
            is_throwable: syntax.types.is_throwable(ty),
        }
    }

    /// Code that turns `error` of this type into `to`, if it can hold each.
    fn conversion(&self, to: &Self) -> Option<TokenStream> {
        let same = self.ty.to_string() == to.ty.to_string();
        if same {
            return Some(quote!(error));
        }
        if !self.is_throwable {
            return None;
        }
        let target = &to.ty;
        if self.members.is_empty() {
            let (variant, _) = to.members.iter().find(|(_, ty)| *ty == self.error)?;
            let variant = rust_ident(variant);
            return Some(quote!(#target::#variant(error)));
        }
        if self.has_literals {
            return None;
        }
        let arms = self
            .members
            .iter()
            .map(|(variant, ty)| {
                let (other, _) = to.members.iter().find(|(_, other)| other == ty)?;
                let (variant, other) = (rust_ident(variant), rust_ident(other));
                let source = &self.ty;
                Some(quote!(#source::#variant(error) => #target::#other(error),))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(quote!(match error { #(#arms)* }))
    }
}
