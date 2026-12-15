//! Procedural macro backing `baml_type`'s `Ty` family.
//!
//! [`ty_family!`](ty_family) takes a single tagged definition of the master
//! `Ty` enum plus a declaration of the family members (`RuntimeTy`,
//! `RealizedTy`, `ConcreteTy`, `ConcreteRealizedTy`) and generates, from that
//! one source of truth:
//!
//! - each member enum (deep self-recursive, or shallow over a designated child
//!   type), with only the variants whose axis is in the member's include-set,
//!   as a node generic over its indirections plus an alias at `Boxed` (see
//!   `node`);
//! - the companion ("satellite") structs threaded per member (e.g.
//!   `RuntimeFunctionParamTy`);
//! - the mechanical `attr`/`with_attr` accessors;
//! - the full conversion matrix (`From` widenings and `TryFrom` narrowings,
//!   owned and by-reference) between every comparable pair of members;
//! - for a `child: interned(Handle)` member, the hash-cons pool's kind enum
//!   and twin satellites, with nested positions holding the handle (see
//!   `interned_member`) — excluded from the matrix and walkers.
//!
//! The semantic impls (`render_with`, `Display`, the `lower_to_runtime`
//! boundary) stay hand-written on the generated types.

use proc_macro::TokenStream;
use quote::quote;
use syn::parse_macro_input;

use crate::parse::{Family, FamilyInput};

mod convert;
mod emit;
mod interned_member;
mod node;
mod parse;

/// Generate the `Ty` family. See the crate docs for the DSL and what is
/// emitted.
#[proc_macro]
pub fn ty_family(input: TokenStream) -> TokenStream {
    let parsed = parse_macro_input!(input as FamilyInput);
    match Family::from_input(parsed) {
        Ok(family) => {
            let types = emit::emit(&family);
            let conversions = convert::emit_conversions(&family);
            quote! { #types #conversions }.into()
        }
        Err(err) => err.to_compile_error().into(),
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;

    use crate::{
        emit,
        parse::{Family, FamilyInput},
    };

    /// Whether a family with a field of type `field` is refused for it.
    fn is_refused(field: &TokenStream) -> bool {
        let input: FamilyInput = syn::parse2(quote! {
            pointers refs;
            axes { core }
            type Ty { includes: [core], child: Self }
            #[derive(Debug, Clone, PartialEq, Eq)]
            pub enum Ty<N: Clone = u32> {
                #[axis(core)]
                Field(#field) = 0,
                #[axis(core)]
                List(Box<Ty<N>>) = 1,
                #[axis(core)]
                Named(N) = 2,
            }
        })
        .expect("the family is well formed");
        let family = Family::from_input(input).expect("the family resolves");
        emit::emit(&family)
            .to_string()
            .contains("ty_family: unsupported")
    }

    #[test]
    fn field_shapes_are_accepted_or_refused() {
        for accepted in [
            quote!(u32),
            quote!(Box<u32>),
            quote!(Vec<u32>),
            quote!(Option<N>),
            quote!(Option<Box<Ty<N>>>),
            quote!(Option<Box<[Ty<N>]>>),
            quote!(Box<[(u32, Ty<N>)]>),
        ] {
            assert!(!is_refused(&accepted), "{accepted}");
        }
        for refused in [
            // `None` would be stored differently in each member.
            quote!(Option<Ty<N>>),
            quote!(Box<[Option<Ty<N>>]>),
            quote!(Option<(u32, Ty<N>)>),
            // The sequence a node can hold is `Box<[..]>`.
            quote!(Vec<Ty<N>>),
        ] {
            assert!(is_refused(&refused), "{refused}");
        }
    }
}
