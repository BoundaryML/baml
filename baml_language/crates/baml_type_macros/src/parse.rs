//! Parsing and resolution of the `ty_family!` DSL.
//!
//! The DSL has five sections, in order:
//! 0. `pointers path::to::module;` — the module of the indirections every
//!    plain member is generic over. It must hold `RefLike`, `ReadRef`,
//!    `CloneRef`, `SameRepr` and `Boxed` (see `baml_type::refs`).
//! 1. `axes { a, b, c, ... }` — the membership categories.
//! 2. one or more `type Name { includes: [..axes..], child: C }` where `C`
//!    is `Self` (deep), another member's name (shallow), or
//!    `interned(path::to::Handle)` (an interned member; see below).
//! 3. zero or more `satellite Name<..> { fields } methods { ... }`.
//! 4. the master `enum`, each variant tagged with exactly one `#[axis(..)]`.
//!
//! The master enum's generics (e.g. `pub enum Ty<N = TypeName>`) are carried by
//! every generated member, so the family is parameterized as a whole — `Ty<N>`,
//! `RuntimeTy<N>`, `RealizedTy<N>`, … A satellite declares its own generics so
//! it can opt out. Nested positions are written out in full in the DSL
//! (`Box<Ty<N>>`, `Box<[FunctionParamTy<N>]>`), so the master `enum` stays
//! readable as ordinary Rust.
//!
//! A field may hold a family type directly (a satellite) or in a tuple, and
//! either of those in a `Box` or a `Box<[..]>`. It may be an `Option` of a box.
//! Any other type with a family type or a `Box` in it is an error, such as a
//! box in a tuple or in another box. A type with neither is kept as it is
//! written. `Self` is an error: a family type is written by its name.
//!
//! A tuple that holds a family type has to be laid out alike in every member
//! that converts to another by reinterpreting, or the family does not build. A
//! satellite always is.
//!
//! [`FamilyInput`] is the raw parse; [`Family`] is the resolved form with axis
//! and child names turned into indices and validated.

use proc_macro2::TokenStream;
use syn::{
    Attribute, Field, Fields, Generics, Ident, ItemEnum, Token, braced, bracketed,
    ext::IdentExt,
    parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

mod kw {
    syn::custom_keyword!(axes);
    syn::custom_keyword!(pointers);
    syn::custom_keyword!(interned);
    syn::custom_keyword!(satellite);
    syn::custom_keyword!(includes);
    syn::custom_keyword!(child);
    syn::custom_keyword!(head);
    syn::custom_keyword!(methods);
}

// ── Raw parse ────────────────────────────────────────────────────────────────

pub(crate) struct FamilyInput {
    pointers: syn::Path,
    axes: Vec<Ident>,
    members: Vec<MemberInput>,
    satellites: Vec<SatelliteInput>,
    master: ItemEnum,
}

struct MemberInput {
    name: Ident,
    includes: Vec<Ident>,
    child: ChildRef,
    /// `head: T` — this member's default for the family's head parameter.
    head: Option<syn::Type>,
}

enum ChildRef {
    /// `child: Self` — a deep, self-recursive member.
    SelfRef,
    /// `child: Other` — a shallow member whose nested positions hold `Other`.
    Named(Ident),
    /// `child: interned(path::to::Handle)` — an interned member whose nested
    /// positions hold the named hash-cons handle type.
    Interned(syn::Type),
}

struct SatelliteInput {
    name: Ident,
    generics: Generics,
    fields: Punctuated<Field, Token![,]>,
    methods: Option<TokenStream>,
}

impl Parse for FamilyInput {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        input.parse::<kw::pointers>()?;
        let pointers = input.call(syn::Path::parse_mod_style)?;
        input.parse::<Token![;]>()?;

        input.parse::<kw::axes>()?;
        let axes_content;
        braced!(axes_content in input);
        // Axis names are a DSL vocabulary, so accept keywords (e.g. `abstract`).
        let axes =
            Punctuated::<Ident, Token![,]>::parse_terminated_with(&axes_content, Ident::parse_any)?
                .into_iter()
                .collect();

        let mut members = Vec::new();
        let mut satellites = Vec::new();
        loop {
            if input.peek(Token![type]) {
                members.push(parse_member(input)?);
            } else if input.peek(kw::satellite) {
                satellites.push(parse_satellite(input)?);
            } else {
                break;
            }
        }

        let master: ItemEnum = input.parse()?;
        Ok(FamilyInput {
            pointers,
            axes,
            members,
            satellites,
            master,
        })
    }
}

fn parse_member(input: ParseStream) -> syn::Result<MemberInput> {
    input.parse::<Token![type]>()?;
    let name: Ident = input.parse()?;
    let content;
    braced!(content in input);

    content.parse::<kw::includes>()?;
    content.parse::<Token![:]>()?;
    let inc_content;
    bracketed!(inc_content in content);
    let includes =
        Punctuated::<Ident, Token![,]>::parse_terminated_with(&inc_content, Ident::parse_any)?
            .into_iter()
            .collect();
    content.parse::<Token![,]>()?;

    content.parse::<kw::child>()?;
    content.parse::<Token![:]>()?;
    let child = if content.peek(Token![Self]) {
        content.parse::<Token![Self]>()?;
        ChildRef::SelfRef
    } else if content.peek(kw::interned) && content.peek2(syn::token::Paren) {
        content.parse::<kw::interned>()?;
        let handle;
        parenthesized!(handle in content);
        ChildRef::Interned(handle.parse::<syn::Type>()?)
    } else {
        ChildRef::Named(content.parse::<Ident>()?)
    };
    let mut head = None;
    if content.peek(Token![,]) && content.peek2(kw::head) {
        content.parse::<Token![,]>()?;
        content.parse::<kw::head>()?;
        content.parse::<Token![:]>()?;
        head = Some(content.parse::<syn::Type>()?);
    }
    let _trailing: Option<Token![,]> = content.parse()?;

    Ok(MemberInput {
        name,
        includes,
        child,
        head,
    })
}

fn parse_satellite(input: ParseStream) -> syn::Result<SatelliteInput> {
    input.parse::<kw::satellite>()?;
    let name: Ident = input.parse()?;
    // Declared like an ordinary struct's generics, defaults included
    // (`<N = TypeName>`), so bare uses of the satellite keep resolving.
    let generics: Generics = input.parse()?;
    let content;
    braced!(content in input);
    let fields =
        Punctuated::<Field, Token![,]>::parse_terminated_with(&content, Field::parse_named)?;

    let methods = if input.peek(kw::methods) {
        input.parse::<kw::methods>()?;
        let m_content;
        braced!(m_content in input);
        Some(m_content.parse::<TokenStream>()?)
    } else {
        None
    };

    Ok(SatelliteInput {
        name,
        generics,
        fields,
        methods,
    })
}

// ── Resolved form ────────────────────────────────────────────────────────────

pub(crate) struct Family {
    /// The module holding the indirections every plain member is generic over
    /// (see `crate::node`), and the traits the generated code names.
    pub(crate) pointers: syn::Path,
    /// The traits the master derives, written out for every node.
    pub(crate) node_attrs: crate::node::NodeAttrs,
    pub(crate) master_ident: Ident,
    /// Attributes on the master `enum`. An interned member is given its derives
    /// as they are written, the master itself its docs.
    pub(crate) master_attrs: Vec<Attribute>,
    /// Generics declared on the master `enum`, shared verbatim by every member
    /// (so `Ty<N>` and `RuntimeTy<N>` are parameterized alike, which is what
    /// makes them layout-comparable at a given `N`). Retains defaults; use
    /// [`Generics::split_for_impl`] where defaults are not permitted.
    pub(crate) generics: Generics,
    pub(crate) members: Vec<Member>,
    pub(crate) satellites: Vec<Satellite>,
    pub(crate) variants: Vec<MVariant>,
}

pub(crate) struct Member {
    pub(crate) name: Ident,
    /// Axis indices this member includes (a variant is present iff its axis is here).
    pub(crate) includes: Vec<usize>,
    /// What this member's nested positions hold.
    pub(crate) child: Child,
    /// `true` for the master member (its name equals [`Family::master_ident`]).
    pub(crate) is_master: bool,
    /// `true` iff `child` points at this member itself.
    pub(crate) deep: bool,
    /// This member's default for the head parameter, when it overrides the
    /// master's (`head: DeclName`). A bare `Ty` in type position means
    /// `Ty<DeclName>` while a bare `RuntimeTy` keeps meaning
    /// `RuntimeTy<TypeName>`: the compile-time members carry the root-based
    /// head, the wire members the name-based one, and each is what its
    /// unqualified spelling denotes.
    pub(crate) head: Option<syn::Type>,
}

/// A member's resolved nested-position type.
pub(crate) enum Child {
    /// A plain tree: nested positions hold this [`Family::members`] index
    /// (the member's own index iff the member is deep).
    Member(usize),
    /// An interned member: nested positions hold this hash-cons handle type
    /// (boxed: a `syn::Type` outweighs the index variant considerably).
    /// The member is the pool's *kind* — the one-level-deep structural layer a
    /// handle dereferences to — so it takes no part in the plain world's
    /// conversion matrix, visitors, or mappers (its layout is alien), and the
    /// head parameter is fixed at its declared default (the pool is
    /// monomorphic).
    Interned(Box<syn::Type>),
}

impl Member {
    /// `generics` with this member's head default applied: the declaration
    /// generics for the member's enum and its satellite twins. Defaults only
    /// matter in declarations (`split_for_impl` strips them), so every impl
    /// stays shared across the family regardless of which default a member
    /// declares.
    pub(crate) fn declaration_generics(&self, generics: &Generics) -> Generics {
        let mut out = generics.clone();
        if let Some(head) = &self.head {
            let param = out
                .params
                .iter_mut()
                .find_map(|p| match p {
                    syn::GenericParam::Type(t) => Some(t),
                    syn::GenericParam::Lifetime(_) | syn::GenericParam::Const(_) => None,
                })
                .expect("a member declaring `head:` needs the family to have a head parameter");
            param.eq_token = Some(Default::default());
            param.default = Some(head.clone());
        }
        out
    }

    /// The family-member index feeding nested positions; `None` for an
    /// interned member (its children are handles, not a member type).
    pub(crate) fn child_member(&self) -> Option<usize> {
        match &self.child {
            Child::Member(idx) => Some(*idx),
            Child::Interned(_) => None,
        }
    }
}

pub(crate) struct Satellite {
    pub(crate) name: Ident,
    /// The satellite's own generics — usually the family's, but declared
    /// separately so a satellite that references no parameterized position can
    /// stay non-generic.
    pub(crate) generics: Generics,
    pub(crate) fields: Punctuated<Field, Token![,]>,
    pub(crate) methods: Option<TokenStream>,
}

pub(crate) struct MVariant {
    /// Variant attributes with `#[axis(..)]` removed (docs etc. retained).
    pub(crate) attrs: Vec<Attribute>,
    pub(crate) ident: Ident,
    pub(crate) fields: Fields,
    pub(crate) axis: usize,
    /// Stable discriminant in the master enum. Gaps are wire-format tombstones.
    pub(crate) discriminant: u8,
}

impl Family {
    pub(crate) fn from_input(input: FamilyInput) -> syn::Result<Self> {
        let FamilyInput {
            pointers,
            axes,
            members,
            satellites,
            master,
        } = input;

        let axis_index = |name: &Ident| -> syn::Result<usize> {
            axes.iter()
                .position(|a| a == name)
                .ok_or_else(|| syn::Error::new(name.span(), format!("unknown axis `{name}`")))
        };
        let member_index = |name: &Ident| -> syn::Result<usize> {
            members.iter().position(|m| &m.name == name).ok_or_else(|| {
                syn::Error::new(name.span(), format!("unknown family member `{name}`"))
            })
        };

        let master_ident = master.ident.clone();

        let resolved_members = members
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let includes = m
                    .includes
                    .iter()
                    .map(&axis_index)
                    .collect::<syn::Result<Vec<_>>>()?;
                let child = match &m.child {
                    ChildRef::SelfRef => Child::Member(i),
                    ChildRef::Named(name) => {
                        let idx = member_index(name)?;
                        // A plain member cannot nest an interned member: the
                        // structural conversion walkers would have to convert
                        // through a handle, which only the hand-written
                        // boundary conversions can do.
                        if matches!(members[idx].child, ChildRef::Interned(_)) {
                            return Err(syn::Error::new(
                                name.span(),
                                format!(
                                    "interned member `{name}` cannot be another member's child"
                                ),
                            ));
                        }
                        Child::Member(idx)
                    }
                    ChildRef::Interned(handle) => {
                        if m.name == master_ident {
                            return Err(syn::Error::new(
                                m.name.span(),
                                "the master member cannot be interned: the master is the \
                                 plain tree every other member converts through",
                            ));
                        }
                        Child::Interned(Box::new(handle.clone()))
                    }
                };
                let deep = matches!(child, Child::Member(idx) if idx == i);
                Ok(Member {
                    name: m.name.clone(),
                    includes,
                    child,
                    is_master: m.name == master_ident,
                    deep,
                    head: m.head.clone(),
                })
            })
            .collect::<syn::Result<Vec<_>>>()?;

        let resolved_satellites = satellites
            .into_iter()
            .map(|s| Satellite {
                name: s.name,
                generics: s.generics,
                fields: s.fields,
                methods: s.methods,
            })
            .collect();

        let variants = master
            .variants
            .into_iter()
            .map(|v| resolve_variant(v, &axis_index))
            .collect::<syn::Result<Vec<_>>>()?;
        // An interned member has no discriminants and is ordered as declared,
        // a plain one by its discriminants: the two have to agree.
        let interned = resolved_members
            .iter()
            .any(|member| matches!(member.child, Child::Interned(_)));
        if interned
            && let Some(pair) = variants
                .windows(2)
                .find(|pair| pair[1].discriminant <= pair[0].discriminant)
        {
            return Err(syn::Error::new(
                pair[1].ident.span(),
                "discriminants must increase in declaration order in a family with an \
                 interned member",
            ));
        }

        let family = Family {
            pointers,
            node_attrs: crate::node::NodeAttrs::from_master(&master.attrs)?,
            master_ident,
            master_attrs: master.attrs,
            generics: master.generics,
            members: resolved_members,
            satellites: resolved_satellites,
            variants,
        };
        crate::node::check(&family)?;
        Ok(family)
    }
}

fn resolve_variant(
    variant: syn::Variant,
    axis_index: &impl Fn(&Ident) -> syn::Result<usize>,
) -> syn::Result<MVariant> {
    let span = variant.ident.span();
    let mut axis_ident: Option<Ident> = None;
    let mut attrs = Vec::new();
    for attr in variant.attrs {
        if attr.path().is_ident("axis") {
            if axis_ident.is_some() {
                return Err(syn::Error::new(
                    span,
                    format!(
                        "variant `{}` has more than one `#[axis(..)]`",
                        variant.ident
                    ),
                ));
            }
            axis_ident = Some(attr.parse_args_with(Ident::parse_any)?);
        } else {
            attrs.push(attr);
        }
    }
    let axis_ident = axis_ident.ok_or_else(|| {
        syn::Error::new(
            span,
            format!(
                "variant `{}` must declare exactly one `#[axis(..)]`",
                variant.ident
            ),
        )
    })?;
    let axis = axis_index(&axis_ident)?;
    let discriminant = match variant.discriminant.as_ref().map(|(_, expr)| expr) {
        Some(syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(value),
            ..
        })) => value.base10_parse::<u8>()?,
        Some(expr) => {
            return Err(syn::Error::new_spanned(
                expr,
                "type-family variants require an explicit u8 integer discriminant",
            ));
        }
        None => {
            return Err(syn::Error::new(
                span,
                format!(
                    "variant `{}` requires an explicit discriminant to stabilize its Borsh tag",
                    variant.ident
                ),
            ));
        }
    };
    Ok(MVariant {
        attrs,
        ident: variant.ident,
        fields: variant.fields,
        axis,
        discriminant,
    })
}
