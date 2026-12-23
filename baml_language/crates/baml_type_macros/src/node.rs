//! Emission of a plain member as a *node generic over its indirections*.
//!
//! The DSL spells a nested position with the pointer the boxed tree uses
//! (`Box<Ty<N>>`, `Box<[Ty<N>]>`). Each plain member and each satellite twin
//! is emitted as a node with one more parameter, `P`, the family of
//! indirections (`RefLike` in the module the DSL's `pointers` clause names):
//!
//! - `Box<X>` becomes `P::One<X>` and `Box<[X]>` becomes `P::Many<X>`;
//! - a family type gains the parameter (`Ty<N>` becomes `TyIn<N, P>`).
//!
//! The name the DSL declares (`Ty`, `RuntimeFunctionParamTy`) is then a type
//! alias of the node at `Boxed`, where the fields are the boxes the DSL
//! wrote. Everything else the macro generates (walkers, mappers, the
//! conversion matrix, satellite methods) and every use outside it is written
//! against that alias and is unaffected by the parameter.
//!
//! A `derive` cannot serve such a node: it bounds the parameter (`P: Clone`)
//! where the bound that matters is on the projection (`P::One<Ty>: Clone`),
//! and stating that bound makes the impl depend on itself. So the traits the
//! master derives are written out here, mirroring what the derive would have
//! produced at `Boxed`:
//!
//! - `Clone` at any family whose indirections can be copied (`CloneRef`);
//! - `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash` and `Debug` at any family
//!   that can be read (`ReadRef`), by reading through each indirection;
//! - the borsh pair at `Boxed` only: the wire format is the boxed tree's, and
//!   decoding has to allocate. Borsh's `EnumExt`, which its derive also
//!   implements, is left out.
//!
//! One thing a derive gives cannot be written out: a constant of a type whose
//! `PartialEq` is derived can be a pattern, and a constant of a node cannot.
//!
//! Each node also gets `with_refs`, which reads it as the same node at a
//! family of indirections with the same representation (`SameRepr`).

use proc_macro2::{Ident, Literal, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Attribute, Field, Fields, GenericParam, Generics, PathArguments, Token, Type, ext::IdentExt,
    punctuated::Punctuated,
};

use crate::{
    convert::{boxed_slice_arg, contains_recursion, path_head, unsupported, wrapper_arg},
    emit::{is_doc, member_variants, satellite_name_for},
    parse::{Family, MVariant},
};

/// The node a member or satellite named `name` is an alias of.
pub(crate) fn node_ident(name: &Ident) -> Ident {
    format_ident!("{}In", name)
}

/// The parameter every node takes for its family of indirections.
pub(crate) fn ptr_param() -> Ident {
    format_ident!("P")
}

/// A trait the master derives and this module writes out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Derived {
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    BorshSerialize,
    BorshDeserialize,
}

/// What the master's attributes ask of every node.
pub(crate) struct NodeAttrs {
    derived: Vec<Derived>,
}

impl NodeAttrs {
    /// Reads the master's `#[derive(..)]` lists. A trait this module cannot
    /// write out is an error rather than a silently missing impl.
    pub(crate) fn from_master(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut derived = Vec::new();
        let mut borsh_discriminant = None;
        for attr in attrs {
            if attr.path().is_ident("derive") {
                let paths =
                    attr.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)?;
                for path in paths {
                    let Some(last) = path.segments.last() else {
                        continue;
                    };
                    let which = match last.ident.to_string().as_str() {
                        "Debug" => Derived::Debug,
                        "Clone" => Derived::Clone,
                        "PartialEq" => Derived::PartialEq,
                        "Eq" => Derived::Eq,
                        "PartialOrd" => Derived::PartialOrd,
                        "Ord" => Derived::Ord,
                        "Hash" => Derived::Hash,
                        "BorshSerialize" => Derived::BorshSerialize,
                        "BorshDeserialize" => Derived::BorshDeserialize,
                        other => {
                            return Err(syn::Error::new_spanned(
                                &path,
                                format!(
                                    "ty_family: cannot derive `{other}` for a node generic over \
                                     its indirections; the supported traits are written out in \
                                     `baml_type_macros::node`"
                                ),
                            ));
                        }
                    };
                    derived.push(which);
                }
            } else if attr.path().is_ident("borsh") {
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("use_discriminant") {
                        let value: syn::LitBool = meta.value()?.parse()?;
                        borsh_discriminant = Some(value.value);
                        Ok(())
                    } else {
                        Err(meta.error("ty_family: unsupported `borsh` option on the master enum"))
                    }
                })?;
            } else if !is_doc(attr) {
                return Err(syn::Error::new_spanned(
                    attr,
                    "ty_family: unsupported attribute on the master enum",
                ));
            }
        }
        let wire = derived.contains(&Derived::BorshSerialize)
            || derived.contains(&Derived::BorshDeserialize);
        if !wire && borsh_discriminant.is_some() {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "ty_family: the `borsh` option is for a family that derives a borsh trait",
            ));
        }
        if wire && borsh_discriminant != Some(true) {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "ty_family: a family with a wire format must declare \
                 `#[borsh(use_discriminant = true)]`: a variant's tag is its explicit discriminant",
            ));
        }
        Ok(NodeAttrs { derived })
    }
}

/// Where a node's nested positions point: the member whose name stands for
/// the master ident (and whose satellites stand for the master's).
struct Cx<'a> {
    family: &'a Family,
    target: &'a Ident,
}

impl Cx<'_> {
    fn refs(&self) -> &syn::Path {
        &self.family.pointers
    }

    /// The field type of a node: the DSL's type with its boxes replaced by
    /// the family's indirections and its family types retargeted to nodes.
    ///
    /// This is where a field's shape is checked: the rest of the module
    /// handles what is accepted here.
    ///
    /// A `Box` inside any other type (`Vec<Box<u32>>`) is refused. Left as it
    /// is, it would be owned on the heap whatever the family, in a tree that
    /// is meant to hold its children another way. A `Box` in a tuple or in
    /// another `Box` could be replaced, but not read by [`Self::view`]: the
    /// tuple or the referent holds an indirection, which does not compare or
    /// format as the box does.
    ///
    /// An `Option` of a family type that is not boxed is refused. It has no
    /// tag of its own: `None` is stored as a tag the node does not use, and
    /// which one that is depends on how many variants the member has. So the
    /// bytes of `None` in one member are not `None` in another, and the
    /// conversions that read one member as another would be wrong. `None` of
    /// an `Option<Box<..>>` is the same bytes in each.
    fn node_type(&self, ty: &Type) -> TokenStream {
        let refs = self.refs();
        let p = ptr_param();
        if let Some(inner) = boxed_slice_arg(ty) {
            if has_box(inner) {
                return unsupported(ty);
            }
            let inner = self.node_type(inner);
            return quote!(<#p as #refs::RefLike>::Many<#inner>);
        }
        if let Some(inner) = wrapper_arg(ty, "Box") {
            if has_box(inner) {
                return unsupported(ty);
            }
            let inner = self.node_type(inner);
            return quote!(<#p as #refs::RefLike>::One<#inner>);
        }
        if let Some(inner) = wrapper_arg(ty, "Option")
            && wrapper_arg(inner, "Box").is_some()
        {
            let inner = self.node_type(inner);
            return quote!(::core::option::Option<#inner>);
        }
        if let Type::Tuple(tuple) = ty {
            if has_box(ty) {
                return unsupported(ty);
            }
            let elems = tuple.elems.iter().map(|elem| self.node_type(elem));
            return quote!(( #(#elems,)* ));
        }
        if let Some(head) = path_head(ty)
            && let Some(node) = self.family_node(head)
        {
            let Type::Path(path) = ty else {
                return unsupported(ty);
            };
            return match &path.path.segments[0].arguments {
                PathArguments::None => quote!(#node<#p>),
                PathArguments::AngleBracketed(args) => {
                    let args = args.args.iter();
                    quote!(#node<#(#args,)* #p>)
                }
                PathArguments::Parenthesized(_) => unsupported(ty),
            };
        }
        // `Self` is the member, spelled so that the rest of the macro does not
        // see a family type: the narrowing walk would pass it by.
        if contains_recursion(self.family, ty) || has_box(ty) || mentions(ty, "Self") {
            return unsupported(ty);
        }
        quote!(#ty)
    }

    /// The node `head` stands for, when it names a family type.
    fn family_node(&self, head: &Ident) -> Option<Ident> {
        if *head == self.family.master_ident {
            return Some(node_ident(self.target));
        }
        self.family
            .satellites
            .iter()
            .find(|sat| sat.name == *head)
            .map(|sat| node_ident(&satellite_name_for(self.target, &sat.name)))
    }

    /// What `place` (a reference to a field of DSL type `ty`) holds, read
    /// through its indirections: a value of a type that compares, hashes and
    /// formats as the boxed field does. A field with no indirection is its
    /// own view.
    fn view(&self, ty: &Type, place: TokenStream) -> TokenStream {
        let refs = self.refs();
        let p = ptr_param();
        if boxed_slice_arg(ty).is_some() {
            return quote!(<#p as #refs::ReadRef>::many(#place));
        }
        if wrapper_arg(ty, "Box").is_some() {
            return quote!(<#p as #refs::ReadRef>::one(#place));
        }
        if !has_box(ty) {
            return place;
        }
        if let Some(inner) = wrapper_arg(ty, "Option") {
            let inner = self.view(inner, quote!(__inner));
            return quote!(#place.as_ref().map(|__inner| #inner));
        }
        unsupported(ty)
    }

    /// An expression cloning what `place` (a reference to a field of DSL
    /// type `ty`) holds.
    fn clone_expr(&self, ty: &Type, place: TokenStream) -> TokenStream {
        let refs = self.refs();
        let p = ptr_param();
        if boxed_slice_arg(ty).is_some() {
            return quote!(<#p as #refs::CloneRef>::clone_many(#place));
        }
        if wrapper_arg(ty, "Box").is_some() {
            return quote!(<#p as #refs::CloneRef>::clone_one(#place));
        }
        if !has_box(ty) {
            return quote!(::core::clone::Clone::clone(#place));
        }
        if let Some(inner) = wrapper_arg(ty, "Option") {
            let inner = self.clone_expr(inner, quote!(__inner));
            return quote!(#place.as_ref().map(|__inner| #inner));
        }
        unsupported(ty)
    }
}

/// Whether `ty` spells a `Box` anywhere: an indirection the node replaces, so
/// that a field of it is not a value of `ty`. A `Box` where the node cannot
/// replace it ([`Cx::node_type`]) is refused.
pub(crate) fn has_box(ty: &Type) -> bool {
    mentions(ty, "Box")
}

/// Whether `name` is written anywhere in `ty`.
fn mentions(ty: &Type, name: &str) -> bool {
    fn walk(tokens: TokenStream, name: &str) -> bool {
        tokens.into_iter().any(|tt| match tt {
            proc_macro2::TokenTree::Ident(id) => id == name,
            proc_macro2::TokenTree::Group(group) => walk(group.stream(), name),
            proc_macro2::TokenTree::Punct(_) | proc_macro2::TokenTree::Literal(_) => false,
        })
    }
    walk(quote!(#ty), name)
}

// ── Generics ─────────────────────────────────────────────────────────────────

/// The impl header pieces for a node declared with `generics` plus the
/// indirection parameter.
struct NodeGenerics<'a> {
    generics: &'a Generics,
    refs: &'a syn::Path,
}

impl NodeGenerics<'_> {
    /// The declared parameters, defaults dropped, each type parameter
    /// additionally bounded by `extra` (as a derive bounds it).
    fn params(&self, extra: Option<&TokenStream>) -> Vec<TokenStream> {
        self.generics
            .params
            .iter()
            .map(|param| match param {
                GenericParam::Type(t) => {
                    let ident = &t.ident;
                    let declared = t.bounds.iter();
                    let extra = extra.into_iter();
                    quote!(#ident: #(#declared +)* #(#extra +)*)
                }
                GenericParam::Lifetime(l) => quote!(#l),
                GenericParam::Const(c) => {
                    let ident = &c.ident;
                    let ty = &c.ty;
                    quote!(const #ident: #ty)
                }
            })
            .collect()
    }

    fn args(&self) -> Vec<TokenStream> {
        generic_args(self.generics)
    }

    /// The impl generics for an impl at every family of indirections that
    /// offers `needs`: `lead` (a lifetime, say) first, then the declared
    /// parameters, each type parameter also bounded by `extra`, then the
    /// family.
    fn impl_generics(
        &self,
        lead: Option<&TokenStream>,
        extra: Option<&TokenStream>,
        needs: &[Needs],
    ) -> TokenStream {
        let lead = lead.into_iter();
        let params = self.params(extra);
        let refs = self.refs;
        let p = ptr_param();
        let bounds = needs.iter().map(|need| match need {
            Needs::Read => quote!(#refs::ReadRef),
            Needs::Clone => quote!(#refs::CloneRef),
        });
        quote!(<#(#lead,)* #(#params,)* #p: #refs::RefLike #(+ #bounds)*>)
    }

    /// `(impl generics, self type)` for an impl on `node` at every family of
    /// indirections that offers `needs`.
    fn at_any(
        &self,
        node: &Ident,
        extra: Option<&TokenStream>,
        needs: &[Needs],
    ) -> (TokenStream, TokenStream) {
        let args = self.args();
        let p = ptr_param();
        (
            self.impl_generics(None, extra, needs),
            quote!(#node<#(#args,)* #p>),
        )
    }

    /// `(impl generics, self type)` for an impl at `Boxed` only.
    fn at_boxed(&self, node: &Ident, extra: Option<&TokenStream>) -> (TokenStream, TokenStream) {
        let params = self.params(extra);
        let args = self.args();
        let refs = self.refs;
        (
            quote!(<#(#params,)*>),
            quote!(#node<#(#args,)* #refs::Boxed>),
        )
    }

    /// The declaration generics of the node: the declared parameters with
    /// their bounds, then the indirection parameter.
    fn declaration(&self) -> TokenStream {
        let params = self.params(None);
        let refs = self.refs;
        let p = ptr_param();
        quote!(<#(#params,)* #p: #refs::RefLike>)
    }

    /// The alias a declared name becomes: `alias_generics` are the member's
    /// declaration generics (defaults kept, bounds dropped: an alias does not
    /// enforce them).
    fn alias(
        &self,
        docs: &[TokenStream],
        name: &Ident,
        node: &Ident,
        alias_generics: &Generics,
    ) -> TokenStream {
        let params = alias_generics.params.iter().map(|param| match param {
            GenericParam::Type(t) => {
                let ident = &t.ident;
                match &t.default {
                    Some(default) => quote!(#ident = #default),
                    None => quote!(#ident),
                }
            }
            GenericParam::Lifetime(l) => {
                let lifetime = &l.lifetime;
                quote!(#lifetime)
            }
            GenericParam::Const(c) => quote!(#c),
        });
        let args = self.args();
        let refs = self.refs;
        quote! {
            #(#docs)*
            pub type #name<#(#params),*> = #node<#(#args,)* #refs::Boxed>;
        }
    }
}

/// `(impl generics, self type)` for an impl on the node `name` is an alias
/// of, at every family of indirections that can be read.
pub(crate) fn readable(
    family: &Family,
    generics: &Generics,
    name: &Ident,
) -> (TokenStream, TokenStream) {
    NodeGenerics {
        generics,
        refs: &family.pointers,
    }
    .at_any(&node_ident(name), None, &[Needs::Read])
}

/// The node `name` is an alias of, at the declared parameters and any family
/// of indirections: `TyIn<N, P>`.
pub(crate) fn node_ty(family: &Family, generics: &Generics, name: &Ident) -> TokenStream {
    let node = node_ident(name);
    let args = NodeGenerics {
        generics,
        refs: &family.pointers,
    }
    .args();
    let p = ptr_param();
    quote!(#node<#(#args,)* #p>)
}

/// The declared parameters as arguments: `N` for `N: Clone`.
pub(crate) fn generic_args(generics: &Generics) -> Vec<TokenStream> {
    generics
        .params
        .iter()
        .map(|param| match param {
            GenericParam::Type(t) => {
                let ident = &t.ident;
                quote!(#ident)
            }
            GenericParam::Lifetime(l) => {
                let lifetime = &l.lifetime;
                quote!(#lifetime)
            }
            GenericParam::Const(c) => {
                let ident = &c.ident;
                quote!(#ident)
            }
        })
        .collect()
}

/// [`Cx::node_type`] of `ty` in a node whose nested positions hold `target`,
/// for code outside this module.
pub(crate) fn node_type(family: &Family, target: &Ident, ty: &Type) -> TokenStream {
    Cx { family, target }.node_type(ty)
}

/// What an impl over every family of indirections asks of the family.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Needs {
    /// Its indirections are read through.
    Read,
    /// Its indirections are copied.
    Clone,
}

/// [`NodeGenerics::impl_generics`], for an impl outside this module.
pub(crate) fn impl_generics(
    family: &Family,
    generics: &Generics,
    lead: Option<&TokenStream>,
    extra: Option<&TokenStream>,
    needs: &[Needs],
) -> TokenStream {
    NodeGenerics {
        generics,
        refs: &family.pointers,
    }
    .impl_generics(lead, extra, needs)
}

/// What `place` (a reference to an indirection to one value) points at.
/// Parenthesized: it flows into method chains.
pub(crate) fn read_one(family: &Family, place: &TokenStream) -> TokenStream {
    let refs = &family.pointers;
    let p = ptr_param();
    quote!((<#p as #refs::ReadRef>::one(#place)))
}

/// The slice `place` (a reference to an indirection to a sequence) points at.
pub(crate) fn read_many(family: &Family, place: &TokenStream) -> TokenStream {
    let refs = &family.pointers;
    let p = ptr_param();
    quote!((<#p as #refs::ReadRef>::many(#place)))
}

/// `with_refs`: the node read as the same node at a family of indirections
/// with the same representation.
fn gen_with_refs(generics: &NodeGenerics, node: &Ident) -> TokenStream {
    let (impl_g, self_ty) = generics.at_any(node, None, &[]);
    let where_c = &generics.generics.where_clause;
    let args = generics.args();
    let refs = generics.refs;
    let p = ptr_param();
    let target = quote!(#node<#(#args,)* __Q>);
    quote! {
        impl #impl_g #self_ty #where_c {
            /// This node, read through the indirections of `__Q`.
            ///
            /// What a tree stored behind raw pointers becomes while what it
            /// points at is known to be there: the same bytes, at a family
            /// whose indirections can be read.
            ///
            /// # Safety
            ///
            /// Every indirection reachable from this node, read as the `__Q`
            /// indirection it has the representation of, is one that `__Q`
            /// allows: for a family that reads through its indirections,
            /// what each points at is a built value that nothing writes for
            /// as long as the family says it can be read.
            pub unsafe fn with_refs<__Q>(&self) -> &#target
            where
                #p: #refs::SameRepr<__Q>,
                __Q: #refs::RefLike,
            {
                const {
                    ::core::assert!(
                        ::core::mem::size_of::<Self>() == ::core::mem::size_of::<#target>()
                            && ::core::mem::align_of::<Self>() == ::core::mem::align_of::<#target>(),
                        "ty_family: two families with the same representation \
                         must give a node the same size and alignment",
                    );
                };
                // SAFETY: `SameRepr` says each indirection of the two
                // families is laid out alike, the node is `repr(C)` around
                // them, and the caller says each is valid as read. The fields of
                // a tuple in it are ordered by their sizes, alignments and
                // niches, which `SameRepr` makes the same.
                unsafe { &*::core::ptr::from_ref(self).cast::<#target>() }
            }
        }
    }
}

// ── What a node is made of ───────────────────────────────────────────────────

/// One constructor of a node: an enum variant, or a struct's only shape.
struct Shape<'a> {
    /// The path that builds and matches it (`Self::List`, or `Self`).
    path: TokenStream,
    /// The name `Debug` prints.
    label: String,
    fields: ShapeFields<'a>,
    /// The enum variant's tag; `None` for a struct.
    tag: Option<u8>,
}

enum ShapeFields<'a> {
    Unit,
    Unnamed(Vec<&'a Field>),
    Named(Vec<&'a Field>),
}

impl<'a> Shape<'a> {
    fn of_variant(variant: &'a MVariant) -> Self {
        let ident = &variant.ident;
        Shape {
            path: quote!(Self::#ident),
            label: ident.unraw().to_string(),
            fields: match &variant.fields {
                Fields::Unit => ShapeFields::Unit,
                Fields::Unnamed(unnamed) => ShapeFields::Unnamed(unnamed.unnamed.iter().collect()),
                Fields::Named(named) => ShapeFields::Named(named.named.iter().collect()),
            },
            tag: Some(variant.discriminant),
        }
    }

    fn of_struct(label: &Ident, fields: &'a Punctuated<Field, Token![,]>) -> Self {
        Shape {
            path: quote!(Self),
            label: label.to_string(),
            fields: ShapeFields::Named(fields.iter().collect()),
            tag: None,
        }
    }

    fn fields(&self) -> &[&'a Field] {
        match &self.fields {
            ShapeFields::Unit => &[],
            ShapeFields::Unnamed(fields) | ShapeFields::Named(fields) => fields,
        }
    }

    /// The names `prefix0`, `prefix1`, … this shape's fields are bound to.
    fn bindings(&self, prefix: &str) -> Vec<Ident> {
        (0..self.fields().len())
            .map(|i| format_ident!("{prefix}{i}"))
            .collect()
    }

    /// A pattern binding every field to `bindings`, or an expression building
    /// the shape from them: the two are spelled alike.
    fn with(&self, bindings: &[TokenStream]) -> TokenStream {
        let path = &self.path;
        match &self.fields {
            ShapeFields::Unit => quote!(#path),
            ShapeFields::Unnamed(_) => quote!(#path ( #(#bindings),* )),
            ShapeFields::Named(fields) => {
                let names = fields.iter().map(|field| &field.ident);
                quote!(#path { #(#names: #bindings),* })
            }
        }
    }

    fn pattern(&self, prefix: &str) -> TokenStream {
        let bindings: Vec<TokenStream> = self
            .bindings(prefix)
            .iter()
            .map(|binding| quote!(#binding))
            .collect();
        self.with(&bindings)
    }

    /// A pattern matching the shape whatever it holds.
    fn any(&self) -> TokenStream {
        let path = &self.path;
        match &self.fields {
            ShapeFields::Unit => quote!(#path),
            ShapeFields::Unnamed(_) => quote!(#path(..)),
            ShapeFields::Named(_) => quote!(#path { .. }),
        }
    }
}

// ── Emission ─────────────────────────────────────────────────────────────────

/// A member enum as a node, its alias, and the traits the master derives.
pub(crate) fn gen_member_node(
    family: &Family,
    name: &Ident,
    child: &Ident,
    variants: &[&MVariant],
    docs: &[TokenStream],
    alias_generics: &Generics,
) -> TokenStream {
    let cx = Cx {
        family,
        target: child,
    };
    let node = node_ident(name);
    let generics = NodeGenerics {
        generics: &family.generics,
        refs: &family.pointers,
    };

    let body = variants.iter().map(|variant| {
        let attrs = &variant.attrs;
        let ident = &variant.ident;
        let disc = Literal::u8_unsuffixed(variant.discriminant);
        let fields = match &variant.fields {
            Fields::Unit => quote!(),
            Fields::Unnamed(unnamed) => {
                let fields = unnamed.unnamed.iter().map(|field| {
                    let attrs = &field.attrs;
                    let ty = cx.node_type(&field.ty);
                    quote!(#(#attrs)* #ty)
                });
                quote!(( #(#fields),* ))
            }
            Fields::Named(named) => {
                let fields = named.named.iter().map(|field| {
                    let attrs = &field.attrs;
                    let ident = &field.ident;
                    let ty = cx.node_type(&field.ty);
                    quote!(#(#attrs)* #ident: #ty)
                });
                quote!({ #(#fields),* })
            }
        };
        quote!(#(#attrs)* #ident #fields = #disc)
    });
    let declaration = generics.declaration();
    let node_doc = format!(
        " [`{name}`] over any family of indirections: `{name}<..>` is this at\n \
         `Boxed`, where each child is owned in a box."
    );
    let alias = generics.alias(docs, name, &node, alias_generics);
    let shapes: Vec<Shape> = variants.iter().map(|v| Shape::of_variant(v)).collect();
    let impls = gen_impls(family, &cx, &generics, &node, &shapes);
    let with_refs = gen_with_refs(&generics, &node);
    quote! {
        #[doc = #node_doc]
        // `repr(C, u8)`: a layout-stable `{ u8 tag, C-union payload }` shared
        // identically across the family, so that a value of one member can be
        // read as another that has its variant (see `crate::convert`).
        #[repr(C, u8)]
        pub enum #node #declaration {
            #(#body),*
        }
        #alias
        #impls
        #with_refs
    }
}

/// A satellite twin as a node, its alias, and the traits the master derives.
pub(crate) fn gen_satellite_node(
    family: &Family,
    member: &Ident,
    sat_name: &Ident,
    sat_generics: &Generics,
    fields: &Punctuated<Field, Token![,]>,
    docs: &[TokenStream],
    alias_generics: &Generics,
) -> TokenStream {
    let cx = Cx {
        family,
        target: member,
    };
    let node = node_ident(sat_name);
    let generics = NodeGenerics {
        generics: sat_generics,
        refs: &family.pointers,
    };
    let body = fields.iter().map(|field| {
        let attrs = &field.attrs;
        let vis = &field.vis;
        let ident = &field.ident;
        let ty = cx.node_type(&field.ty);
        quote!(#(#attrs)* #vis #ident: #ty)
    });
    let declaration = generics.declaration();
    let node_doc = format!(
        " [`{sat_name}`] over any family of indirections: `{sat_name}<..>` is\n \
         this at `Boxed`."
    );
    let alias = generics.alias(docs, sat_name, &node, alias_generics);
    // `Debug` prints the declared name: the node's own is an artifact of the
    // parameter, and what a boxed satellite printed before it had one.
    let shapes = [Shape::of_struct(sat_name, fields)];
    let impls = gen_impls(family, &cx, &generics, &node, &shapes);
    let with_refs = gen_with_refs(&generics, &node);
    quote! {
        #[doc = #node_doc]
        // `repr(C)`: a fixed field order shared across the family so a satellite
        // is layout-identical to its siblings (they differ only in the recursive
        // field's member type), letting the enum-level conversion reinterpret a
        // `Box<[FunctionParamTy]>` field as `Box<[RuntimeFunctionParamTy]>` soundly.
        #[repr(C)]
        pub struct #node #declaration {
            #(#body),*
        }
        #alias
        #impls
        #with_refs
    }
}

/// Refuses a family that no node could be written for, where it is declared.
/// The generated code would not compile either, but would not say why.
pub(crate) fn check(family: &Family) -> syn::Result<()> {
    let p = ptr_param();
    let generics =
        std::iter::once(&family.generics).chain(family.satellites.iter().map(|sat| &sat.generics));
    for param in generics.flat_map(|generics| &generics.params) {
        let ident = match param {
            GenericParam::Type(t) => &t.ident,
            GenericParam::Const(c) => &c.ident,
            GenericParam::Lifetime(_) => continue,
        };
        if *ident == p {
            return Err(taken(ident, &p));
        }
    }
    for variant in &family.variants {
        check_attrs(&variant.attrs)?;
        variant
            .fields
            .iter()
            .try_for_each(|field| check_field(field, &p))?;
    }
    for sat in &family.satellites {
        sat.fields
            .iter()
            .try_for_each(|field| check_field(field, &p))?;
        if !sat.fields.iter().any(|field| takes_ptr(family, field)) {
            return Err(syn::Error::new_spanned(
                &sat.name,
                format!(
                    "ty_family: `{}` holds no family type and no box, so it is the same for \
                     every member; declare it outside the family",
                    sat.name
                ),
            ));
        }
    }
    for member in &family.members {
        let nests = member_variants(family, member)
            .flat_map(|variant| &variant.fields)
            .any(|field| takes_ptr(family, field));
        if member.child_member().is_some() && !nests {
            return Err(syn::Error::new_spanned(
                &member.name,
                format!(
                    "ty_family: no variant of `{}` holds a family type or a box, so it cannot \
                     be generic over its indirections",
                    member.name
                ),
            ));
        }
    }
    Ok(())
}

/// Whether a node uses its indirection parameter in `field`.
fn takes_ptr(family: &Family, field: &Field) -> bool {
    has_box(&field.ty) || contains_recursion(family, &field.ty)
}

fn check_field(field: &Field, p: &Ident) -> syn::Result<()> {
    check_attrs(&field.attrs)?;
    if mentions(&field.ty, &p.to_string()) {
        return Err(taken(&field.ty, p));
    }
    Ok(())
}

fn taken(at: &impl quote::ToTokens, p: &Ident) -> syn::Error {
    syn::Error::new_spanned(
        at,
        format!("ty_family: the name `{p}` is taken: every node has a parameter of that name"),
    )
}

/// The impls written out here follow no `#[borsh(..)]` on a variant or field.
fn check_attrs(attrs: &[Attribute]) -> syn::Result<()> {
    match attrs.iter().find(|attr| attr.path().is_ident("borsh")) {
        Some(attr) => Err(syn::Error::new_spanned(
            attr,
            "ty_family: `borsh` options on a variant or field are not supported",
        )),
        None => Ok(()),
    }
}

fn gen_impls(
    family: &Family,
    cx: &Cx,
    generics: &NodeGenerics,
    node: &Ident,
    shapes: &[Shape],
) -> TokenStream {
    let mut out = TokenStream::new();
    for derived in &family.node_attrs.derived {
        out.extend(match derived {
            Derived::Clone => gen_clone(cx, generics, node, shapes),
            Derived::PartialEq => gen_partial_eq(cx, generics, node, shapes),
            Derived::Eq => gen_eq(cx, generics, node, shapes),
            Derived::PartialOrd => gen_ord(cx, generics, node, shapes, OrdKind::Partial),
            Derived::Ord => gen_ord(cx, generics, node, shapes, OrdKind::Total),
            Derived::Hash => gen_hash(cx, generics, node, shapes),
            Derived::Debug => gen_debug(cx, generics, node, shapes),
            Derived::BorshSerialize => gen_borsh_serialize(generics, node, shapes),
            Derived::BorshDeserialize => gen_borsh_deserialize(generics, node, shapes),
        });
    }
    out
}

/// The views of a shape's fields bound with `prefix`.
fn views(cx: &Cx, shape: &Shape, prefix: &str) -> Vec<TokenStream> {
    shape
        .fields()
        .iter()
        .zip(shape.bindings(prefix))
        .map(|(field, binding)| cx.view(&field.ty, quote!(#binding)))
        .collect()
}

fn gen_clone(cx: &Cx, generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::core::clone::Clone);
    let (impl_g, self_ty) = generics.at_any(node, Some(&bound), &[Needs::Clone]);
    let where_c = &generics.generics.where_clause;
    let arms = shapes.iter().map(|shape| {
        let pattern = shape.pattern("__a");
        let clones: Vec<TokenStream> = shape
            .fields()
            .iter()
            .zip(shape.bindings("__a"))
            .map(|(field, binding)| cx.clone_expr(&field.ty, quote!(#binding)))
            .collect();
        let built = shape.with(&clones);
        quote!(#pattern => #built,)
    });
    quote! {
        impl #impl_g ::core::clone::Clone for #self_ty #where_c {
            fn clone(&self) -> Self {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

fn gen_partial_eq(cx: &Cx, generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::core::cmp::PartialEq);
    let (impl_g, self_ty) = generics.at_any(node, Some(&bound), &[Needs::Read]);
    let where_c = &generics.generics.where_clause;
    let arms = shapes
        .iter()
        .filter(|shape| !shape.fields().is_empty())
        .map(|shape| {
            let left = shape.pattern("__a");
            let right = shape.pattern("__b");
            let left_views = views(cx, shape, "__a");
            let right_views = views(cx, shape, "__b");
            quote!((#left, #right) => #(#left_views == #right_views)&&*,)
        });
    // As the derive: which variant it is settles most unequal pairs, so that
    // is compared first. What is left is two nodes of one variant, equal
    // unless it has fields that differ.
    let same_variant = (shapes.len() > 1).then(|| {
        quote! {
            ::core::mem::discriminant(self) == ::core::mem::discriminant(other) &&
        }
    });
    let no_fields = (shapes.len() > 1).then(|| quote!(_ => true,));
    quote! {
        impl #impl_g ::core::cmp::PartialEq for #self_ty #where_c {
            fn eq(&self, other: &Self) -> bool {
                #same_variant match (self, other) {
                    #(#arms)*
                    #no_fields
                }
            }
        }
    }
}

/// `Eq` has nothing to write out, but it holds only if every field is `Eq`. A
/// derive checks that, so this does too, in a function that is never called.
fn gen_eq(cx: &Cx, generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::core::cmp::Eq);
    let (impl_g, self_ty) = generics.at_any(node, Some(&bound), &[Needs::Read]);
    let where_c = &generics.generics.where_clause;
    let arms = shapes.iter().map(|shape| {
        let pattern = shape.pattern("__a");
        let field_views = views(cx, shape, "__a");
        quote!(#pattern => { #(__is_eq(&#field_views);)* })
    });
    quote! {
        impl #impl_g ::core::cmp::Eq for #self_ty #where_c {}

        impl #impl_g #self_ty #where_c {
            #[expect(dead_code)]
            fn __fields_are_eq(&self) {
                fn __is_eq<__T: ::core::cmp::Eq>(_: &__T) {}
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum OrdKind {
    Partial,
    Total,
}

/// `PartialOrd` or `Ord`, as the derive orders: by variant (the explicit
/// discriminant), then by each field in turn.
fn gen_ord(
    cx: &Cx,
    generics: &NodeGenerics,
    node: &Ident,
    shapes: &[Shape],
    kind: OrdKind,
) -> TokenStream {
    let (bound, trait_path, method, ret, equal) = match kind {
        OrdKind::Partial => (
            quote!(::core::cmp::PartialOrd),
            quote!(::core::cmp::PartialOrd),
            quote!(partial_cmp),
            quote!(::core::option::Option<::core::cmp::Ordering>),
            quote!(::core::option::Option::Some(::core::cmp::Ordering::Equal)),
        ),
        OrdKind::Total => (
            quote!(::core::cmp::Ord),
            quote!(::core::cmp::Ord),
            quote!(cmp),
            quote!(::core::cmp::Ordering),
            quote!(::core::cmp::Ordering::Equal),
        ),
    };
    let (impl_g, self_ty) = generics.at_any(node, Some(&bound), &[Needs::Read]);
    let where_c = &generics.generics.where_clause;
    let arms = shapes.iter().map(|shape| {
        let left = shape.pattern("__a");
        let right = shape.pattern("__b");
        let left_views = views(cx, shape, "__a");
        let right_views = views(cx, shape, "__b");
        quote! {
            (#left, #right) => {
                #(
                    match #trait_path::#method(&#left_views, &#right_views) {
                        #equal => {}
                        __unequal => return __unequal,
                    }
                )*
                #equal
            }
        }
    });
    let by_tag = (shapes.len() > 1).then(|| {
        let tags = shapes.iter().map(|shape| {
            let any = shape.any();
            let tag = shape.tag.map(Literal::u8_unsuffixed);
            quote!(#any => #tag,)
        });
        quote! {
            _ => {
                let __tag = |__node: &Self| -> u8 {
                    match __node {
                        #(#tags)*
                    }
                };
                #trait_path::#method(&__tag(self), &__tag(other))
            }
        }
    });
    quote! {
        impl #impl_g #trait_path for #self_ty #where_c {
            fn #method(&self, other: &Self) -> #ret {
                match (self, other) {
                    #(#arms)*
                    #by_tag
                }
            }
        }
    }
}

fn gen_hash(cx: &Cx, generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::core::hash::Hash);
    let (impl_g, self_ty) = generics.at_any(node, Some(&bound), &[Needs::Read]);
    let where_c = &generics.generics.where_clause;
    // As the derive: which variant it is, where there is more than one, and
    // then its fields.
    let variant = (shapes.len() > 1)
        .then(|| quote!(::core::hash::Hash::hash(&::core::mem::discriminant(self), state);));
    let arms = shapes.iter().map(|shape| {
        let pattern = shape.pattern("__a");
        let field_views = views(cx, shape, "__a");
        quote! {
            #pattern => {
                #(::core::hash::Hash::hash(&#field_views, state);)*
            }
        }
    });
    quote! {
        impl #impl_g ::core::hash::Hash for #self_ty #where_c {
            fn hash<__H: ::core::hash::Hasher>(&self, state: &mut __H) {
                #variant
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

fn gen_debug(cx: &Cx, generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::core::fmt::Debug);
    let (impl_g, self_ty) = generics.at_any(node, Some(&bound), &[Needs::Read]);
    let where_c = &generics.generics.where_clause;
    let arms = shapes.iter().map(|shape| {
        let pattern = shape.pattern("__a");
        let label = &shape.label;
        let field_views = views(cx, shape, "__a");
        let body = match &shape.fields {
            ShapeFields::Unit => quote!(f.write_str(#label)),
            ShapeFields::Unnamed(_) => quote! {
                f.debug_tuple(#label)
                    #(.field(&#field_views))*
                    .finish()
            },
            ShapeFields::Named(fields) => {
                let names = fields
                    .iter()
                    .map(|field| field.ident.as_ref().map(|name| name.unraw().to_string()));
                quote! {
                    f.debug_struct(#label)
                        #(.field(#names, &#field_views))*
                        .finish()
                }
            }
        };
        quote!(#pattern => #body,)
    });
    quote! {
        impl #impl_g ::core::fmt::Debug for #self_ty #where_c {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

/// The encoding the borsh derive writes: a variant's tag byte, then each
/// field in declaration order. A boxed field is concrete here, so it encodes
/// itself.
fn gen_borsh_serialize(generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::borsh::BorshSerialize);
    let (impl_g, self_ty) = generics.at_boxed(node, Some(&bound));
    let where_c = &generics.generics.where_clause;
    let arms = shapes.iter().map(|shape| {
        let pattern = shape.pattern("__a");
        let bindings = shape.bindings("__a");
        let tag = shape.tag.map(|tag| {
            let tag = Literal::u8_suffixed(tag);
            quote!(writer.write_all(&#tag.to_le_bytes())?;)
        });
        quote! {
            #pattern => {
                #tag
                #(::borsh::BorshSerialize::serialize(#bindings, writer)?;)*
            }
        }
    });
    quote! {
        impl #impl_g ::borsh::BorshSerialize for #self_ty #where_c {
            fn serialize<__W: ::borsh::io::Write>(
                &self,
                writer: &mut __W,
            ) -> ::core::result::Result<(), ::borsh::io::Error> {
                match self {
                    #(#arms)*
                }
                ::core::result::Result::Ok(())
            }
        }
    }
}

fn gen_borsh_deserialize(generics: &NodeGenerics, node: &Ident, shapes: &[Shape]) -> TokenStream {
    let bound = quote!(::borsh::BorshDeserialize);
    let (impl_g, self_ty) = generics.at_boxed(node, Some(&bound));
    let where_c = &generics.generics.where_clause;
    let build = |shape: &Shape| {
        let reads: Vec<TokenStream> = shape
            .fields()
            .iter()
            .map(|_| quote!(::borsh::BorshDeserialize::deserialize_reader(reader)?))
            .collect();
        shape.with(&reads)
    };
    let body = if shapes.iter().all(|shape| shape.tag.is_some()) {
        let arms = shapes.iter().map(|shape| {
            let tag = shape.tag.map(Literal::u8_suffixed);
            let built = build(shape);
            quote!(#tag => #built,)
        });
        quote! {
            let __tag = <u8 as ::borsh::BorshDeserialize>::deserialize_reader(reader)?;
            ::core::result::Result::Ok(match __tag {
                #(#arms)*
                _ => {
                    return ::core::result::Result::Err(::borsh::io::Error::new(
                        ::borsh::io::ErrorKind::InvalidData,
                        ::std::format!("Unexpected variant tag: {:?}", __tag),
                    ));
                }
            })
        }
    } else {
        let built = shapes.iter().map(build);
        quote!(::core::result::Result::Ok(#(#built)*))
    };
    quote! {
        impl #impl_g ::borsh::BorshDeserialize for #self_ty #where_c {
            fn deserialize_reader<__R: ::borsh::io::Read>(
                reader: &mut __R,
            ) -> ::core::result::Result<Self, ::borsh::io::Error> {
                #body
            }
        }
    }
}
