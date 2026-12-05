//! Procedural macros behind `baml_heap2_types`'s object layouts.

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
