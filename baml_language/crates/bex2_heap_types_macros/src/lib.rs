//! Procedural macros behind `bex2_heap_types`'s object layouts.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Error, Field, Fields, Result, Type, parse_macro_input};

/// Makes the accessors of a layout that ends in a slice.
///
/// A `Ref` or a `Mut` to such a layout is one word, with no length for the
/// slice, so it cannot deref to the struct. For a struct `S` this makes:
///
/// - On `Ref<'h, S>`, one method per field, named as the field is, that
///   returns a `&'h` to it. The slice is as long as `ObjectTail` says.
/// - On `Mut<'_, S>`, one method named as the slice is with `_mut` after it,
///   that returns the slice to write.
///
/// A method has the visibility and the documentation of its field. None is
/// made for `header`: every layout has `Ref::header`.
///
/// Only the slice can be written. The fields before it are what the length
/// of the slice is read from, so writing one could leave the slice longer
/// than the object.
///
/// Nothing else is made public: how a thin pointer becomes one that carries
/// the length of the slice stays inside what this makes, because the object
/// is what says how long its slice is, and not whoever reads it.
///
/// What this makes names `crate::Ref`, so it is for the crate that defines
/// the layouts.
#[proc_macro_derive(ThinAccess)]
pub fn thin_access(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand(input: &DeriveInput) -> Result<TokenStream2> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "`ThinAccess` is for a layout, which has no parameters",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "`ThinAccess` is for a struct with named fields",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(
            name,
            "`ThinAccess` is for a struct with named fields",
        ));
    };
    let mut before_tail: Vec<&Field> = fields.named.iter().collect();
    let tail = before_tail.pop().ok_or_else(|| {
        Error::new_spanned(name, "`ThinAccess` is for a layout that ends in a slice")
    })?;
    let Type::Slice(tail_ty) = &tail.ty else {
        return Err(Error::new_spanned(
            &tail.ty,
            "`ThinAccess` is for a layout that ends in a slice: a sized layout is read through `Deref`",
        ));
    };

    let getters = before_tail
        .iter()
        // Every layout has `Ref::header`.
        .filter(|field| field.ident.as_ref().is_some_and(|ident| ident != "header"))
        .map(|field| {
            let docs: Vec<_> = docs(field).collect();
            let (vis, ident, ty) = (&field.vis, &field.ident, &field.ty);
            quote! {
                #(#docs)*
                #[inline]
                #vis fn #ident(self) -> &'h #ty {
                    // SAFETY: this refers to a live object, and the field is
                    // before its tail.
                    unsafe { &(*with_tail_of(self.addr(), 0)).#ident }
                }
            }
        });

    let tail_docs: Vec<_> = docs(tail).collect();
    let (tail_vis, tail_ident, tail_elem) = (&tail.vis, &tail.ident, &tail_ty.elem);
    let tail_mut_ident = tail_ident
        .as_ref()
        .map(|ident| format_ident!("{ident}_mut"));

    // In a block, so that the two functions are in reach of the accessors
    // and of nothing else.
    Ok(quote! {
        const _: () = {
            /// A pointer to the object at `start`, with `len` elements in
            /// its tail.
            fn with_tail_of(
                start: ::core::ptr::NonNull<()>,
                len: ::core::primitive::usize,
            ) -> *mut #name {
                // A cast from a slice keeps its length and not the type of
                // its elements.
                ::core::ptr::slice_from_raw_parts_mut(
                    start.cast::<crate::TombstoneObject>().as_ptr(),
                    len,
                ) as *mut #name
            }

            /// A pointer to all of the object at `start`.
            ///
            /// # Safety
            ///
            /// `start` is a live object of this layout.
            unsafe fn whole(start: ::core::ptr::NonNull<()>) -> *mut #name {
                // SAFETY: the fields before the tail of a live object can be
                // read, and whatever says how long its tail is is allocated
                // for as long as it is.
                let len = unsafe {
                    <#name as crate::ObjectTail>::tail_len(&*with_tail_of(start, 0))
                };
                let len = <::core::primitive::usize as ::core::convert::TryFrom<u64>>::try_from(len)
                    .unwrap_or_else(|_| ::core::unreachable!("the tail of an object is in memory"));
                with_tail_of(start, len)
            }

            impl<'h> crate::Ref<'h, #name> {
                #(#getters)*

                #(#tail_docs)*
                #[inline]
                #tail_vis fn #tail_ident(self) -> &'h [#tail_elem] {
                    // SAFETY: this refers to a live object, and the pointer
                    // is to all of it.
                    unsafe { &(*whole(self.addr())).#tail_ident }
                }
            }

            impl crate::Mut<'_, #name> {
                #(#tail_docs)*
                #[inline]
                #tail_vis fn #tail_mut_ident(&mut self) -> &mut [#tail_elem] {
                    // SAFETY: this has a live object to itself, and the
                    // pointer is to all of it.
                    unsafe { &mut (*whole(self.addr())).#tail_ident }
                }
            }
        };
    })
}

/// Makes the recipe a `repr(C)` struct is baked from, and what bakes it.
///
/// For a struct `S` this makes `SRecipe`, with a field for each field of
/// `S` that holds what `Bake::Recipe` of the field's type says, and
/// `impl Bake for S` that writes each at the offset of its field. A struct
/// that ends in a slice has a `Vec` of its elements' recipes for it, and is
/// `BakeTailed`.
///
/// - `#[bake(object_layout = Variant)]` on the struct: it is a heap object, whose
///   first field is its `header`. The recipe has no field for it; what is
///   written is the header of an object of that `ObjectLayout`.
/// - `#[bake(as = Type)]` on a field: it is baked as `Type` is, for a field
///   whose own type does not say enough about what it holds.
///
/// A `repr(C, u8)` enum can be baked too: its recipe is an enum of the same
/// variants, and what is written is the variant's number and then its
/// fields, laid out as the language says such an enum is.
///
/// What this makes names `crate::Bake`, so it is for the crate that defines
/// it.
#[proc_macro_derive(Bake, attributes(bake))]
pub fn bake(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_bake(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand_bake(input: &DeriveInput) -> Result<TokenStream2> {
    let name = &input.ident;
    let data = match &input.data {
        Data::Struct(data) => data,
        Data::Enum(data) => return expand_bake_enum(input, data),
        Data::Union(_) => {
            return Err(Error::new_spanned(
                name,
                "`Bake` is for a struct with named fields or a `repr(C, u8)` enum",
            ));
        }
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(
            name,
            "`Bake` is for a struct with named fields",
        ));
    };
    if !has_repr(input, "C") {
        return Err(Error::new_spanned(
            name,
            "`Bake` is for a `repr(C)` struct: no other has a layout to write bytes for",
        ));
    }
    refuse_packed(input)?;

    let mut layout = None;
    for attribute in input.attrs.iter().filter(|a| a.path().is_ident("bake")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("object_layout") {
                if layout.is_some() {
                    return Err(meta.error("a heap object has one `object_layout`"));
                }
                layout = Some(meta.value()?.parse::<syn::Ident>()?);
                Ok(())
            } else {
                Err(meta.error("expected `object_layout = Variant`"))
            }
        })?;
    }

    let mut fields: Vec<&Field> = fields.named.iter().collect();
    if layout.is_some() {
        let first = fields.first().and_then(|field| field.ident.as_ref());
        if first.is_none_or(|ident| ident != "header") {
            return Err(Error::new_spanned(
                name,
                "a heap object's first field is its `header`",
            ));
        }
        refuse_bake_attribute(&fields.remove(0).attrs)?;
    }
    let tail = match fields.last().map(|field| &field.ty) {
        Some(Type::Slice(slice)) => {
            let field = fields.pop().expect("there is a last field");
            refuse_bake_attribute(&field.attrs)?;
            Some((field, &*slice.elem))
        }
        _ => None,
    };
    if tail.is_some() && layout.is_none() {
        return Err(Error::new_spanned(
            name,
            "a struct that ends in a slice is baked as a heap object: say its `object_layout`",
        ));
    }

    // What each field is baked as: its own type unless it says otherwise.
    let baked_as = fields
        .iter()
        .map(|field| {
            let mut baked_as = None;
            for attribute in field.attrs.iter().filter(|a| a.path().is_ident("bake")) {
                attribute.parse_nested_meta(|meta| {
                    if meta.path.is_ident("as") {
                        baked_as = Some(meta.value()?.parse::<Type>()?);
                        Ok(())
                    } else {
                        Err(meta.error("expected `as = Type`"))
                    }
                })?;
            }
            Ok(baked_as.unwrap_or_else(|| field.ty.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let idents: Vec<_> = fields.iter().map(|field| &field.ident).collect();

    let recipe = format_ident!("{name}Recipe");
    let type_params: Vec<_> = input.generics.type_params().map(|p| &p.ident).collect();
    let (_, type_generics, _) = input.generics.split_for_impl();
    let docs = format!("What a [`{name}`] is baked from: what each of its fields holds.");

    let tail_field = tail.map(|(field, element)| {
        let ident = &field.ident;
        quote! { pub #ident: ::std::vec::Vec<<#element as crate::Bake>::Recipe<Outside>>, }
    });
    let tail_ident = tail.map(|(field, _)| &field.ident);
    let header = layout.as_ref().map(|layout| {
        quote! {
            <crate::ObjectHeader as crate::Bake>::bake(crate::ObjectLayout::#layout, __at, __into);
        }
    });

    // Where the tail starts: after the field before it, at the alignment of
    // its elements, as `repr(C)` places it.
    let tail_items = tail.map(|(field, element)| {
        let ident = &field.ident;
        let before = match (idents.last(), fields.last()) {
            (Some(ident), Some(field)) => {
                let ty = &field.ty;
                quote! { ::core::mem::offset_of!(#name, #ident) + ::core::mem::size_of::<#ty>() }
            }
            _ => quote! { ::core::mem::size_of::<crate::ObjectHeader>() },
        };
        quote! {
            impl #name {
                const BAKED_TAIL_OFFSET: usize =
                    (#before).next_multiple_of(::core::mem::align_of::<#element>());
            }

            const _: () = assert!(
                ::core::mem::align_of::<#element>() <= 16,
                "tailed arena object elements cannot exceed 16-byte arena alignment"
            );

            impl crate::BakeTailed for #name {
                const ALIGN: usize = 16;

                fn size_with_tail(len: usize) -> usize {
                    (Self::BAKED_TAIL_OFFSET + len * ::core::mem::size_of::<#element>())
                        .next_multiple_of(Self::ALIGN)
                }

                fn tail_len<Outside>(recipe: &Self::Recipe<Outside>) -> usize {
                    recipe.#ident.len()
                }
            }
        }
    });
    let bake_tail = tail.map(|(field, element)| {
        let ident = &field.ident;
        quote! {
            for (__index, __element) in #ident.into_iter().enumerate() {
                let __offset =
                    #name::BAKED_TAIL_OFFSET + __index * ::core::mem::size_of::<#element>();
                <#element as crate::Bake>::bake(__element, __at + __offset, __into);
            }
        }
    });

    Ok(quote! {
        #[doc = #docs]
        pub struct #recipe<#(#type_params: crate::Bake,)* Outside> {
            #(pub #idents: <#baked_as as crate::Bake>::Recipe<Outside>,)*
            #tail_field
        }

        impl<#(#type_params: crate::Bake),*> crate::Bake for #name #type_generics {
            type Recipe<Outside> = #recipe<#(#type_params,)* Outside>;

            fn bake<__Sink: crate::DefinitionSink>(
                __recipe: Self::Recipe<__Sink::Outside>,
                __at: usize,
                __into: &mut crate::DefinitionWriter<'_, __Sink>,
            ) {
                let #recipe { #(#idents,)* #tail_ident } = __recipe;
                #header
                #(<#baked_as as crate::Bake>::bake(
                    #idents,
                    __at + ::core::mem::offset_of!(#name #type_generics, #idents),
                    __into,
                );)*
                #bake_tail
            }
        }

        #tail_items
    })
}

/// What bakes a `repr(C, u8)` enum: a byte that says which variant, then the
/// variant's fields as a `repr(C)` struct of them would lie, starting where
/// the most aligned variant's fields can.
fn expand_bake_enum(input: &DeriveInput, data: &syn::DataEnum) -> Result<TokenStream2> {
    let name = &input.ident;
    if !(has_repr(input, "C") && has_repr(input, "u8")) {
        return Err(Error::new_spanned(
            name,
            "`Bake` is for a `repr(C, u8)` enum: no other has a layout to write bytes for",
        ));
    }
    refuse_packed(input)?;
    refuse_bake_attribute(&input.attrs)?;
    for variant in &data.variants {
        refuse_bake_attribute(&variant.attrs)?;
        for field in &variant.fields {
            refuse_bake_attribute(&field.attrs)?;
        }
    }
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "`Bake` is for an enum with no parameters",
        ));
    }
    let recipe = format_ident!("{name}Recipe");
    let docs = format!("What a [`{name}`] is baked from: which variant, and what its fields hold.");

    let mut recipe_variants = Vec::new();
    let mut mirrors = Vec::new();
    let mut mirror_names = Vec::new();
    let mut arms = Vec::new();
    for (number, variant) in data.variants.iter().enumerate() {
        if let Some((_, discriminant)) = &variant.discriminant {
            return Err(Error::new_spanned(
                discriminant,
                "a baked enum's variants are numbered in order",
            ));
        }
        let number = u8::try_from(number)
            .map_err(|_| Error::new_spanned(variant, "a `u8` numbers at most 256 variants"))?;
        let ident = &variant.ident;
        let mirror = format_ident!("__{ident}");
        mirror_names.push(mirror.clone());
        // The fields, as a struct of them: named if the variant's are, and
        // numbered if not.
        let (members, types): (Vec<syn::Member>, Vec<&Type>) = variant
            .fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let member = field
                    .ident
                    .clone()
                    .map_or_else(|| syn::Member::from(index), syn::Member::from);
                (member, &field.ty)
            })
            .unzip();
        let bindings: Vec<_> = (0..members.len())
            .map(|index| format_ident!("field_{index}"))
            .collect();
        match &variant.fields {
            Fields::Named(_) => {
                recipe_variants.push(quote! {
                    #ident { #(#members: <#types as crate::Bake>::Recipe<Outside>),* }
                });
                mirrors.push(quote! {
                    #[repr(C)]
                    #[allow(dead_code, non_camel_case_types)]
                    struct #mirror { #(#members: #types),* }
                });
            }
            Fields::Unnamed(_) => {
                recipe_variants.push(quote! {
                    #ident(#(<#types as crate::Bake>::Recipe<Outside>),*)
                });
                mirrors.push(quote! {
                    #[repr(C)]
                    #[allow(dead_code, non_camel_case_types)]
                    struct #mirror(#(#types),*);
                });
            }
            Fields::Unit => {
                recipe_variants.push(quote! { #ident });
                mirrors.push(quote! {
                    #[repr(C)]
                    #[allow(dead_code, non_camel_case_types)]
                    struct #mirror;
                });
            }
        }
        arms.push(quote! {
            #recipe::#ident { #(#members: #bindings),* } => {
                __into.bytes(__at, &[#number]);
                #(<#types as crate::Bake>::bake(
                    #bindings,
                    __at + FIELDS + ::core::mem::offset_of!(#mirror, #members),
                    __into,
                );)*
            }
        });
    }

    let has_fields = data.variants.iter().any(|v| !v.fields.is_empty());
    let recipe_decl = if has_fields {
        quote! {
            #[doc = #docs]
            pub enum #recipe<Outside> {
                #(#recipe_variants,)*
            }
        }
    } else {
        quote! {
            #[doc = #docs]
            pub enum #recipe {
                #(#recipe_variants,)*
            }
        }
    };
    let recipe_type = if has_fields {
        quote! { #recipe<Outside> }
    } else {
        quote! { #recipe }
    };

    Ok(quote! {
        #recipe_decl

        const _: () = {
            #(#mirrors)*

            /// Where a variant's fields start: after the byte that says
            /// which it is, at the alignment of the most aligned variant.
            const FIELDS: usize = {
                let mut align = 1;
                #(if ::core::mem::align_of::<#mirror_names>() > align {
                    align = ::core::mem::align_of::<#mirror_names>();
                })*
                1usize.next_multiple_of(align)
            };

            impl crate::Bake for #name {
                type Recipe<Outside> = #recipe_type;

                fn bake<__Sink: crate::DefinitionSink>(
                    __recipe: Self::Recipe<__Sink::Outside>,
                    __at: usize,
                    __into: &mut crate::DefinitionWriter<'_, __Sink>,
                ) {
                    match __recipe {
                        #(#arms)*
                    }
                }
            }
        };
    })
}

/// A `bake` attribute where the derive reads none is an error, and not
/// something that silently does nothing.
fn refuse_bake_attribute(attributes: &[syn::Attribute]) -> Result<()> {
    match attributes.iter().find(|a| a.path().is_ident("bake")) {
        Some(attribute) => Err(Error::new_spanned(
            attribute,
            "`bake` says nothing here: it is `object_layout` on a struct, or `as` on a field \
             of one that is neither its header nor its tail",
        )),
        None => Ok(()),
    }
}

/// A packed type's fields are not where the bytes are written for.
fn refuse_packed(input: &DeriveInput) -> Result<()> {
    if has_repr(input, "packed") {
        return Err(Error::new_spanned(
            &input.ident,
            "`Bake` is not for a `repr(packed)` type",
        ));
    }
    Ok(())
}

/// Whether a type's `repr` says `what`, among whatever else it says.
fn has_repr(input: &DeriveInput, what: &str) -> bool {
    input
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("repr"))
        .any(|attribute| {
            let mut found = false;
            // Whatever else the `repr` says is not looked at.
            let _ = attribute.parse_nested_meta(|meta| {
                found |= meta.path.is_ident(what);
                if meta.input.peek(syn::token::Paren) {
                    let inner;
                    syn::parenthesized!(inner in meta.input);
                    let _: TokenStream2 = inner.parse()?;
                }
                Ok(())
            });
            found
        })
}

/// The documentation of a field, for the methods made from it.
fn docs(field: &Field) -> impl Iterator<Item = &syn::Attribute> {
    field
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
}

// Rust tests: what a derive writes cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use syn::{DeriveInput, parse_quote};

    /// What the derive makes of `input`, with no spaces, or `Err` with what
    /// it says is wrong.
    fn expand(input: &DeriveInput) -> Result<String, String> {
        super::expand(input)
            .map(|tokens| tokens.to_string().replace(' ', ""))
            .map_err(|error| error.to_string())
    }

    fn layout() -> DeriveInput {
        parse_quote! {
            pub struct S {
                pub header: ObjectHeader,
                count: u64,
                /// The tail.
                pub(crate) tail: [u64],
            }
        }
    }

    #[test]
    fn an_accessor_has_the_visibility_of_its_field() {
        let made = expand(&layout()).unwrap();
        assert!(made.contains("fncount(self)->&'hu64"), "{made}");
        assert!(!made.contains("pubfncount"), "{made}");
        assert!(made.contains("pub(crate)fntail(self)->&'h[u64]"), "{made}");
        assert!(
            made.contains("pub(crate)fntail_mut(&mutself)->&mut[u64]"),
            "{made}"
        );
    }

    #[test]
    fn an_accessor_has_the_documentation_of_its_field() {
        let made = expand(&layout()).unwrap();
        assert_eq!(made.matches("Thetail.").count(), 2, "{made}");
    }

    #[test]
    fn the_header_has_no_accessor() {
        let made = expand(&layout()).unwrap();
        assert!(!made.contains("fnheader"), "{made}");
    }

    #[test]
    fn the_fields_before_the_tail_are_read_with_none_of_it() {
        let made = expand(&layout()).unwrap();
        assert!(
            made.contains("&(*with_tail_of(self.addr(),0)).count"),
            "{made}"
        );
        assert!(made.contains("tail_len(&*with_tail_of(start,0))"), "{made}");
    }

    #[test]
    fn what_is_not_a_layout_that_ends_in_a_slice_is_refused() {
        let refused: [DeriveInput; 5] = [
            parse_quote! { struct S<T> { tail: [T] } },
            parse_quote! { enum S { A } },
            parse_quote! { struct S(u8, [u8]); },
            parse_quote! { struct S {} },
            parse_quote! { struct S { count: u8 } },
        ];
        for input in &refused {
            let error = expand(input).unwrap_err();
            assert!(error.contains("`ThinAccess` is for"), "{error}");
        }
    }
}
