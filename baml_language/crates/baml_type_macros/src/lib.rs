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
        convert, emit,
        parse::{Family, FamilyInput},
    };

    /// Whether a family with a field of type `field` is refused for it.
    fn is_refused(field: &TokenStream) -> bool {
        let input: FamilyInput = syn::parse2(quote! {
            pointers refs;
            axes { core, extra }
            type Ty { includes: [core, extra], child: Self }
            type CoreTy { includes: [core], child: Self }
            type ShallowTy { includes: [core], child: CoreTy }
            #[derive(Debug, Clone, PartialEq, Eq)]
            pub enum Ty<N: Clone = u32> {
                #[axis(core)]
                Field(#field) = 0,
                #[axis(core)]
                List(Box<Ty<N>>) = 1,
                #[axis(core)]
                Named(N) = 2,
                #[axis(extra)]
                Extra = 3,
            }
        })
        .expect("the family is well formed");
        let family = Family::from_input(input).expect("the family resolves");
        [emit::emit(&family), convert::emit_conversions(&family)]
            .iter()
            .any(|out| out.to_string().contains("ty_family: unsupported"))
    }

    /// A family that cannot be generated is one error about the declaration.
    #[test]
    fn a_family_without_nodes_is_refused() {
        let error = |declared: TokenStream, variants: TokenStream| {
            let input: FamilyInput = syn::parse2(quote! {
                pointers refs;
                axes { core, leaf }
                type Ty { includes: [core, leaf], child: Self }
                type LeafTy { includes: [leaf], child: Ty }
                #declared
                #[derive(Debug)]
                pub enum Ty<N: Clone = u32> {
                    #[axis(core)]
                    List(Box<Ty<N>>) = 0,
                    #variants
                }
            })
            .expect("the family is well formed");
            Family::from_input(input).err().map(|e| e.to_string())
        };
        let refused = |declared, variants, why: &str| {
            let error = error(declared, variants).expect("the family is refused");
            assert!(error.contains(why), "{error}");
        };
        let boxed = quote!(#[axis(leaf)] Boxed(Box<u32>) = 1,);

        assert_eq!(error(quote!(), boxed.clone()), None);
        refused(
            quote!(),
            quote!(
                #[axis(leaf)]
                Leaf(N) = 1,
            ),
            "no variant of `LeafTy` holds a family type or a box",
        );
        refused(
            quote!(satellite Span<N> { pub start: N } methods {}),
            boxed.clone(),
            "`Span` holds no family type and no box",
        );
        refused(
            quote!(),
            quote!(#[axis(leaf)] Boxed(Box<u32>, P) = 1,),
            "the name `P` is taken",
        );
        refused(
            quote!(),
            quote!(#[axis(leaf)] Boxed(#[borsh(skip)] Box<u32>) = 1,),
            "`borsh` options on a variant or field",
        );
        // Only an interned member is ordered as declared.
        let out_of_order = quote!(
            #[axis(leaf)]
            Boxed(Box<u32>) = 2,
            #[axis(core)]
            Late = 1,
        );
        assert_eq!(error(quote!(), out_of_order.clone()), None);
        refused(
            quote!(type InternTy { includes: [core], child: interned(Handle) }),
            out_of_order,
            "discriminants must increase",
        );
    }

    #[test]
    fn field_shapes_are_accepted_or_refused() {
        for accepted in [
            quote!(u32),
            quote!(Box<u32>),
            quote!(Vec<u32>),
            quote!(Option<N>),
            quote!((u32, N)),
            quote!(Option<Box<Ty<N>>>),
            quote!(Option<Box<[Ty<N>]>>),
            quote!((u32, Ty<N>)),
            quote!(Box<[(u32, Ty<N>)]>),
        ] {
            assert!(!is_refused(&accepted), "{accepted}");
        }
        for refused in [
            // `None` would be stored differently in each member.
            quote!(Option<Ty<N>>),
            quote!(Box<[Option<Ty<N>>]>),
            quote!(Option<(u32, Ty<N>)>),
            // The only `Option` of a box is one right around it.
            quote!(Option<Option<Box<Ty<N>>>>),
            quote!(Option<Option<Box<u32>>>),
            // The sequence a node can hold is `Box<[..]>`.
            quote!(Vec<Ty<N>>),
            // The member, where the conversions would not see it.
            quote!(Box<Self>),
            // This box would stay a box whatever the family.
            quote!(Vec<Box<u32>>),
            // These would hold an indirection, not what it points at.
            quote!((Box<u32>, u32)),
            quote!(Box<[(u32, Box<Ty<N>>)]>),
            quote!(Box<Box<u32>>),
        ] {
            assert!(is_refused(&refused), "{refused}");
        }
    }
}
