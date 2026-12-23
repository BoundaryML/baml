//! Reads what BAML passes a binding into values of its own.
//!
//! A binding is lent the lists, maps and class instances among its arguments
//! where they are in BAML's memory, and an `async` one gets handles of them.
//! The bodies of the port take plain values, which the types crate that baml
//! generates has a struct or an enum for. What reads one is written here, from
//! that crate, so it goes by the names baml chose.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use quote::ToTokens as _;
use syn::ext::IdentExt as _;

/// The types crate, as the filled crate names it.
pub(crate) const TYPES: &str = "crate::port_bindings";

/// The module of the types crate that has the traits to implement.
const TRAITS: &str = "impls";

/// The parts of the types crate that say how to read a type of it.
#[derive(Default)]
struct Types<'a> {
    /// The class structs that Rust has values of, by path.
    classes: BTreeMap<String, &'a syn::ItemStruct>,
    enums: BTreeMap<String, &'a syn::ItemEnum>,
    /// The structs whose methods read the fields of a class, by its path.
    readers: BTreeMap<String, String>,
    /// The methods of each `impl`, in the order of the fields, by its path.
    methods: BTreeMap<String, Vec<&'a syn::Ident>>,
}

impl<'a> Types<'a> {
    fn visit(&mut self, items: &'a [syn::Item], module: &str) {
        let at = |name: &syn::Ident| format!("{module}::{name}");
        for item in items {
            match item {
                syn::Item::Mod(m) => {
                    if let Some((_, items)) = &m.content
                        && !(module == TYPES && m.ident == TRAITS)
                    {
                        self.visit(items, &at(&m.ident));
                    }
                }
                // `Throws` is what a binding gives, and none is passed.
                syn::Item::Struct(_) | syn::Item::Enum(_) if module == TYPES => {}
                syn::Item::Struct(s) if matches!(s.fields, syn::Fields::Named(_)) => {
                    self.classes.insert(at(&s.ident), s);
                }
                // One Rust has no value of is an enum without variants.
                syn::Item::Enum(e) if !e.variants.is_empty() => {
                    self.enums.insert(at(&e.ident), e);
                }
                syn::Item::Impl(i) if i.trait_.is_none() => {
                    if let syn::Type::Path(of) = &*i.self_ty
                        && let Some(of) = of.path.segments.last()
                    {
                        let methods = i.items.iter().filter_map(|i| match i {
                            syn::ImplItem::Fn(f) => Some(&f.sig.ident),
                            _ => None,
                        });
                        self.methods.insert(at(&of.ident), methods.collect());
                    }
                }
                syn::Item::Macro(m) => {
                    if let Some((class, reader)) = reader(&m.mac) {
                        self.readers.insert(at(&class), at(&reader));
                    }
                }
                _ => {}
            }
        }
    }
}

/// The class and its reader that `glue::class!(Class { read: Reader, .. })`
/// names.
fn reader(m: &syn::Macro) -> Option<(syn::Ident, syn::Ident)> {
    let name = m.path.segments.last()?;
    if name.ident != "class" {
        return None;
    }
    let parse = |input: syn::parse::ParseStream| {
        let class = input.call(syn::Ident::parse_any)?;
        let of;
        syn::braced!(of in input);
        of.call(syn::Ident::parse_any)?;
        of.parse::<syn::Token![:]>()?;
        let reader = of.call(syn::Ident::parse_any)?;
        of.parse::<proc_macro2::TokenStream>()?;
        Ok((class, reader))
    };
    m.parse_body_with(parse).ok()
}

/// `value`, of the type of the field but with nothing boxed, as the field
/// has it: a class boxes a field that can hold the class again.
fn boxed(ty: &syn::Type, value: &str) -> String {
    fn args(ty: &syn::Type) -> Option<(String, Vec<&syn::Type>)> {
        let syn::Type::Path(p) = ty else { return None };
        let last = p.path.segments.last()?;
        let args = match &last.arguments {
            syn::PathArguments::AngleBracketed(args) => args
                .args
                .iter()
                .filter_map(|a| match a {
                    syn::GenericArgument::Type(t) => Some(t),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        };
        Some((last.ident.to_string(), args))
    }
    let has_box = ty.to_token_stream().to_string().contains(":: Box <");
    if !has_box {
        return value.to_owned();
    }
    if let syn::Type::Tuple(t) = ty {
        let parts = t.elems.iter().enumerate();
        let parts = parts.map(|(i, ty)| format!("{},", boxed(ty, &format!("tuple.{i}"))));
        return format!("{{ let tuple = {value}; ({}) }}", parts.collect::<String>());
    }
    match args(ty) {
        Some((name, args)) if name == "Box" && args.len() == 1 => {
            format!("::std::boxed::Box::new({value})")
        }
        Some((name, args)) if name == "Option" && args.len() == 1 => {
            format!("{value}.map(|some| {})", boxed(args[0], "some"))
        }
        _ => value.to_owned(),
    }
}

/// The code that reads each type of the types crate `file`; that of an
/// `async` binding too if there is one.
pub(crate) fn readers(file: &syn::File, asynchronous: bool) -> String {
    let mut types = Types::default();
    types.visit(&file.items, TYPES);
    let mut out = PRELUDE.to_owned();
    if asynchronous {
        out.push_str(HELD);
    }
    for (path, class) in &types.classes {
        let Some(reader) = types.readers.get(path) else {
            continue;
        };
        let Some(methods) = types.methods.get(reader) else {
            continue;
        };
        // By its path: a `Ref` has methods of its own, which a field can have
        // the name of.
        let fields = class.fields.iter().zip(methods).map(|(field, method)| {
            let name = field.ident.as_ref().expect("a named field");
            let value = format!("Own::own({reader}::{method}(&self))");
            format!("{name}: {},", boxed(&field.ty, &value))
        });
        let fields: String = fields.collect();
        let _ = writeln!(
            out,
            "impl Own for Ref<'_, {path}> {{ type Owned = {path}; fn own(self) -> {path} {{ {path} {{ {fields} }} }} }}"
        );
    }
    for (path, e) in &types.enums {
        union(&mut out, path, e, asynchronous);
    }
    out.push_str("}\n");
    out
}

/// Writes how to read the enum `e`, and which class makes which variant.
fn union(out: &mut String, path: &str, e: &syn::ItemEnum, asynchronous: bool) {
    let params: Vec<_> = e.generics.type_params().collect();
    let names: Vec<String> = params.iter().map(|p| p.ident.to_string()).collect();
    let args = names.join(", ");
    let arms = |read: &str| {
        let arms = e.variants.iter().map(|v| {
            let name = &v.ident;
            let holds = v.fields.iter().next().map(|f| &f.ty);
            // A variant that BAML lends is named by a parameter of its own.
            let lent = |t: &syn::Type| names.contains(&t.to_token_stream().to_string());
            match holds {
                None => format!("{path}::{name} => {path}::{name},"),
                Some(t) if lent(t) => {
                    format!("{path}::{name}(value) => {path}::{name}({read}),")
                }
                Some(_) => format!("{path}::{name}(value) => {path}::{name}(value),"),
            }
        });
        format!("match self {{ {} }}", arms.collect::<String>())
    };
    let bounds = |bound: &str| {
        let bounds = names.iter().map(|n| format!("{n}: {bound}"));
        bounds.collect::<Vec<_>>().join(", ")
    };
    let owned = |bound: &str| {
        let owned = names.iter().map(|n| format!("<{n} as {bound}>::Owned"));
        format!("{path}<{}>", owned.collect::<Vec<_>>().join(", "))
    };
    let _ = writeln!(
        out,
        "impl<{}> Own for {path}<{args}> {{ type Owned = {}; fn own(self) -> Self::Owned {{ {} }} }}",
        bounds("Own"),
        owned("Own"),
        arms("Own::own(value)"),
    );
    if asynchronous {
        let _ = writeln!(
            out,
            "impl<'b, {}> OwnHeld<'b> for {path}<{args}> {{ type Owned = {}; fn own_held(self, baml: &'b Baml<'_>) -> Self::Owned {{ let _ = baml; {} }} }}",
            bounds("OwnHeld<'b>"),
            owned("OwnHeld<'b>"),
            arms("OwnHeld::own_held(value, baml)"),
        );
    }
    for (param, name) in params.iter().zip(&names) {
        let variant = e.variants.iter().find(|v| {
            let holds = v.fields.iter().next();
            holds.is_some_and(|f| f.ty.to_token_stream().to_string() == *name)
        });
        let (Some(variant), Some(syn::Type::Path(class))) = (variant, &param.default) else {
            continue;
        };
        // A class of the types crate, and not a `Vec` of one.
        if class
            .path
            .segments
            .first()
            .is_none_or(|s| s.ident != "crate")
        {
            continue;
        }
        let class = class.path.segments.iter().skip(1);
        let class = class.fold(TYPES.to_owned(), |path, s| format!("{path}::{}", s.ident));
        let variant = &variant.ident;
        // One of a single variant has no other to give back.
        let other = if e.variants.len() > 1 {
            "other => ::core::result::Result::Err(other),"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "impl Member<{class}> for {path} {{ fn of(member: {class}) -> Self {{ {path}::{variant}(member) }} fn member(self) -> ::core::result::Result<{class}, Self> {{ match self {{ {path}::{variant}(member) => ::core::result::Result::Ok(member), {other} }} }} }}"
        );
    }
}

/// Whether the binding with the signature `sig` is `async`.
pub(crate) fn is_async(sig: &syn::Signature) -> bool {
    sig.asyncness.is_some()
}

/// What a binding does before its body: gives each parameter as `__p0`,
/// `__p1`, ..., with no `baml` among them. A string is a `&str`, but for an
/// `async` binding, which another thread can run the body of.
pub(crate) fn parameters(sig: &syn::Signature) -> Result<String, String> {
    let name = sig.ident.unraw();
    let mut params = vec![];
    for arg in &sig.inputs {
        let syn::FnArg::Typed(arg) = arg else {
            return Err(format!("{name} takes `self`"));
        };
        let syn::Pat::Ident(p) = &*arg.pat else {
            return Err(format!("{name} has a pattern parameter"));
        };
        params.push((p.ident.to_string(), &*arg.ty));
    }
    let mut out = String::new();
    if !is_async(sig) {
        for (i, (param, ty)) in params.iter().enumerate() {
            let is_text = matches!(ty, syn::Type::Path(p) if p.path.is_ident("BamlStr"));
            let _ = if is_text {
                writeln!(out, "let __p{i}: &str = &{param};")
            } else {
                writeln!(out, "let __p{i} = crate::port_own::Own::own({param});")
            };
        }
        return Ok(out);
    }
    // The first is `baml`.
    for (i, (param, ty)) in params.iter().skip(1).enumerate() {
        let is_held = ty.to_token_stream().to_string().contains("Handle <");
        let _ = if is_held {
            writeln!(
                out,
                "let __p{i} = baml.access(|baml| crate::port_own::OwnHeld::own_held({param}, baml)).await;"
            )
        } else {
            writeln!(out, "let __p{i} = {param};")
        };
    }
    Ok(out)
}

const PRELUDE: &str = r#"
#[doc(hidden)]
#[allow(clippy::all)]
pub mod port_own {
    use crate::port_bindings::{Array, BamlBytes, BamlStr, BamlType, BigInt, Map, Ref, RustObject, Str};

    /// What a binding is lent, as a value of its own.
    pub trait Own {
        type Owned;
        fn own(self) -> Self::Owned;
    }

    /// A union that has the class `M` among its members.
    pub trait Member<M>: Sized {
        fn of(member: M) -> Self;
        fn member(self) -> ::core::result::Result<M, Self>;
    }

    macro_rules! plain {
        ($($ty:ty),*) => {$(
            impl Own for $ty {
                type Owned = $ty;
                fn own(self) -> $ty {
                    self
                }
            }
        )*};
    }
    plain!(i64, f64, bool, (), BigInt, BamlStr, BamlBytes, RustObject);

    impl<T> Own for ::std::sync::Arc<T> {
        type Owned = Self;
        fn own(self) -> Self {
            self
        }
    }

    impl Own for Ref<'_, Str> {
        type Owned = BamlStr;
        fn own(self) -> BamlStr {
            self.keep()
        }
    }

    impl<T: Own> Own for ::core::option::Option<T> {
        type Owned = ::core::option::Option<T::Owned>;
        fn own(self) -> Self::Owned {
            self.map(Own::own)
        }
    }

    impl<'a, T: BamlType> Own for Ref<'a, Array<T>>
    where
        T::Ref<'a>: Own,
    {
        type Owned = ::std::vec::Vec<<T::Ref<'a> as Own>::Owned>;
        fn own(self) -> Self::Owned {
            self.iter().map(Own::own).collect()
        }
    }

    impl<'a, K: BamlType, V: BamlType> Own for Ref<'a, Map<K, V>>
    where
        K::Ref<'a>: Own,
        V::Ref<'a>: Own,
    {
        type Owned = ::std::vec::Vec<(<K::Ref<'a> as Own>::Owned, <V::Ref<'a> as Own>::Owned)>;
        fn own(self) -> Self::Owned {
            self.iter().map(|(k, v)| (k.own(), v.own())).collect()
        }
    }

    macro_rules! tuples {
        ($(($($name:ident $at:tt),+))*) => {$(
            impl<$($name: Own),+> Own for ($($name,)+) {
                type Owned = ($($name::Owned,)+);
                fn own(self) -> Self::Owned {
                    ($(self.$at.own(),)+)
                }
            }
        )*};
    }
    tuples! {
        (A 0)
        (A 0, B 1)
        (A 0, B 1, C 2)
        (A 0, B 1, C 2, D 3)
        (A 0, B 1, C 2, D 3, E 4)
        (A 0, B 1, C 2, D 3, E 4, F 5)
        (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
        (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
    }
"#;

const HELD: &str = r#"
    use crate::port_bindings::{Baml, Handle};

    /// What an `async` binding holds, as a value of its own.
    pub trait OwnHeld<'b> {
        type Owned;
        fn own_held(self, baml: &'b Baml<'_>) -> Self::Owned;
    }

    impl<'b, 's, T: 'b> OwnHeld<'b> for Handle<'s, T>
    where
        Ref<'b, T>: Own,
    {
        type Owned = <Ref<'b, T> as Own>::Owned;
        fn own_held(self, baml: &'b Baml<'_>) -> Self::Owned {
            baml.get(&self).own()
        }
    }

    impl<'b, T: OwnHeld<'b>> OwnHeld<'b> for ::core::option::Option<T> {
        type Owned = ::core::option::Option<T::Owned>;
        fn own_held(self, baml: &'b Baml<'_>) -> Self::Owned {
            self.map(|held| held.own_held(baml))
        }
    }

    macro_rules! held_plain {
        ($($ty:ty),*) => {$(
            impl OwnHeld<'_> for $ty {
                type Owned = $ty;
                fn own_held(self, _: &Baml<'_>) -> $ty {
                    self
                }
            }
        )*};
    }
    held_plain!(i64, f64, bool, (), BigInt, BamlStr, BamlBytes, RustObject);

    impl<T> OwnHeld<'_> for ::std::sync::Arc<T> {
        type Owned = Self;
        fn own_held(self, _: &Baml<'_>) -> Self {
            self
        }
    }

    macro_rules! held_tuples {
        ($(($($name:ident $at:tt),+))*) => {$(
            impl<'b, $($name: OwnHeld<'b>),+> OwnHeld<'b> for ($($name,)+) {
                type Owned = ($($name::Owned,)+);
                fn own_held(self, baml: &'b Baml<'_>) -> Self::Owned {
                    ($(self.$at.own_held(baml),)+)
                }
            }
        )*};
    }
    held_tuples! {
        (A 0)
        (A 0, B 1)
        (A 0, B 1, C 2)
        (A 0, B 1, C 2, D 3)
        (A 0, B 1, C 2, D 3, E 4)
        (A 0, B 1, C 2, D 3, E 4, F 5)
        (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
        (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
    }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_is_read_by_the_names_of_its_reader() {
        let file = syn::parse_str(
            r#"
            pub mod root {
                pub enum X<XA = crate::root::X_A, XB = crate::root::X_B> { XA(XA), XB(XB) }
                pub struct X_A { pub read: i64, pub next: ::std::option::Option<::std::boxed::Box<crate::root::X>> }
                impl X_A { pub fn new() {} }
                pub struct X_AFields<'a>(crate::Ref<'a, X_A>);
                impl<'a> X_AFields<'a> { pub fn read_(&self) -> i64 { 0 } pub fn next(&self) {} }
                crate::glue::class!(X_A { read: X_AFields, write: X_AFieldsMut, exact: true, symbol: s });
                pub enum X_B {}
            }
            pub mod impls { pub struct Not { a: i64 } }
            "#,
        )
        .unwrap();
        let text = readers(&file, false);
        syn::parse_file(&text).unwrap();
        assert!(
            text.contains("read: Own::own(crate::port_bindings::root::X_AFields::read_(&self)),"),
            "{text}"
        );
        assert!(
            text.contains("next: Own::own(crate::port_bindings::root::X_AFields::next(&self)).map(|some| ::std::boxed::Box::new(some)),"),
            "{text}"
        );
        assert!(
            text.contains("impl Member<crate::port_bindings::root::X_A>"),
            "{text}"
        );
        assert!(!text.contains("Not"), "{text}");
    }

    #[test]
    fn strings_are_borrowed_unless_the_binding_is_async() {
        let of = |text: &str| {
            let f: syn::ItemFn = syn::parse_str(text).unwrap();
            parameters(&f.sig).unwrap()
        };
        assert_eq!(
            of("fn f(r#type: BamlStr, n: i64) {}"),
            "let __p0: &str = &r#type;\nlet __p1 = crate::port_own::Own::own(n);\n"
        );
        let held = of("async fn f(baml: &mut AsyncBaml<'_>, s: BamlStr, x: Handle<'_, X>) {}");
        assert!(
            held.starts_with("let __p0 = s;\nlet __p1 = baml.access("),
            "{held}"
        );
    }
}
