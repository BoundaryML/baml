use std::collections::HashSet;

use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::{Fields, GenericArgument, Index, PathArguments, Type};

use crate::{
    emit::{member_variants, satellite_name_for, with_clone_bounds},
    node::{
        Needs, generic_args, impl_generics, node_ident, node_ty, node_type, ptr_param, read_many,
        read_one,
    },
    parse::{Child, Family, MVariant, Member, Satellite},
};

pub(crate) fn emit_conversions(family: &Family) -> TokenStream {
    let mut out = TokenStream::new();

    for (i, member) in family.members.iter().enumerate() {
        if (0..family.members.len()).any(|j| j != i && is_le(family, i, j)) {
            out.extend(gen_error(&member.name));
        }
        if let Child::Member(child_idx) = member.child
            && child_idx != i
        {
            out.extend(gen_error_bridge(family, child_idx, i));
        }
    }

    for (sub, sup) in comparable_pairs(family) {
        if family.members[sub].deep && family.members[sup].deep {
            out.extend(gen_layout_check(family, sub, sup));
            out.extend(gen_widen_reinterpret(family, sub, sup));
            out.extend(gen_as_upcast(family, sub, sup));
            out.extend(gen_narrow_reinterpret(family, sub, sup));
        } else {
            out.extend(gen_widen(family, sub, sup));
            out.extend(gen_narrow(family, sub, sup));
        }
    }

    for (sub, sup) in comparable_pairs(family) {
        if family.members[sub].deep && family.members[sup].deep {
            for sat in &family.satellites {
                out.extend(gen_sat(family, sub, sup, sat));
            }
        }
    }

    out
}

fn member_ty(family: &Family, idx: usize) -> TokenStream {
    let name = &family.members[idx].name;
    let (_, ty_g, _) = family.generics.split_for_impl();
    quote!(#name #ty_g)
}

fn member_node(family: &Family, idx: usize) -> TokenStream {
    node_ty(family, &family.generics, &family.members[idx].name)
}

fn sat_node(family: &Family, idx: usize, sat: &Satellite) -> TokenStream {
    let name = satellite_name_for(&family.members[idx].name, &sat.name);
    node_ty(family, &sat.generics, &name)
}

fn sat_ty(family: &Family, idx: usize, sat: &Satellite) -> TokenStream {
    let name = satellite_name_for(&family.members[idx].name, &sat.name);
    let (_, ty_g, _) = sat.generics.split_for_impl();
    quote!(#name #ty_g)
}

fn reinterpret_owned(from: &TokenStream, to: &TokenStream, value: TokenStream) -> TokenStream {
    quote! {
        {
            let __src = ::core::mem::ManuallyDrop::<#from>::new(#value);
            unsafe { ::core::ptr::read((&raw const __src).cast::<#to>()) }
        }
    }
}

fn gen_layout_check(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let check = layout_check_name(family, sub, sup);
    let sub_ty = member_node(family, sub);
    let sup_ty = member_node(family, sup);
    let (_, _, where_c) = family.generics.split_for_impl();
    let impl_g = impl_generics(family, &family.generics, None, None, &[]);
    let sizes = layout_assert(&sub_ty, &sup_ty);

    let mut tuples = Vec::new();
    for v in member_variants(family, &family.members[sub]) {
        for field in &v.fields {
            collect_tuples(family, &field.ty, &mut tuples);
        }
    }
    for field in family.satellites.iter().flat_map(|sat| &sat.fields) {
        collect_tuples(family, &field.ty, &mut tuples);
    }
    let tuple_checks = tuples.into_iter().map(|tuple| {
        let at = |member: usize| {
            node_type(
                family,
                &family.members[member].name,
                &Type::Tuple(tuple.clone()),
            )
        };
        let (a, b) = (at(sub), at(sup));
        let sizes = layout_assert(&a, &b);
        let offsets = (0..tuple.elems.len()).map(|i| {
            let i = Index::from(i);
            quote! {
                ::core::assert!(
                    ::core::mem::offset_of!(#a, #i) == ::core::mem::offset_of!(#b, #i),
                    "ty_family: a tuple that holds a family type is laid out \
                     differently in two members; use a satellite in its place",
                );
            }
        });
        quote!(#sizes #(#offsets)*)
    });
    quote! {
        const fn #check #impl_g () #where_c {
            #sizes
            #(#tuple_checks)*
        }
    }
}

fn collect_tuples<'a>(family: &Family, ty: &'a Type, out: &mut Vec<&'a syn::TypeTuple>) {
    if !contains_recursion(family, ty) {
        return;
    }
    if let Type::Tuple(tuple) = ty {
        out.push(tuple);
        for elem in &tuple.elems {
            collect_tuples(family, elem, out);
        }
    } else if let Some(inner) = boxed_slice_arg(ty)
        .or_else(|| wrapper_arg(ty, "Box"))
        .or_else(|| wrapper_arg(ty, "Option"))
    {
        collect_tuples(family, inner, out);
    }
}

fn layout_check_name(family: &Family, sub: usize, sup: usize) -> Ident {
    format_ident!(
        "__layout_{}_as_{}",
        snake_ident(&family.members[sub].name),
        snake_ident(&family.members[sup].name),
    )
}

fn layout_check(family: &Family, sub: usize, sup: usize, refs: &TokenStream) -> TokenStream {
    let check = layout_check_name(family, sub, sup);
    let args = generic_args(&family.generics);
    quote!(const { #check::<#(#args,)* #refs>() };)
}

fn layout_assert(a: &TokenStream, b: &TokenStream) -> TokenStream {
    quote! {
        ::core::assert!(
            ::core::mem::size_of::<#a>() == ::core::mem::size_of::<#b>()
                && ::core::mem::align_of::<#a>() == ::core::mem::align_of::<#b>(),
            "ty_family: family members must share size and alignment for a \
             zero-cost transmute conversion",
        );
    }
}

fn snake_ident(id: &Ident) -> String {
    let s = id.to_string();
    let mut snake = String::with_capacity(s.len() + 4);
    for (i, ch) in s.char_indices() {
        if ch.is_ascii_uppercase() {
            if i != 0 {
                snake.push('_');
            }
            snake.push(ch.to_ascii_lowercase());
        } else {
            snake.push(ch);
        }
    }
    snake
}

fn as_method_name(target: &Ident) -> Ident {
    format_ident!("as_{}", snake_ident(target))
}

fn gen_widen_reinterpret(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sub_ty = member_node(family, sub);
    let sup_ty = member_node(family, sup);
    let p = ptr_param();
    let check = layout_check(family, sub, sup, &quote!(#p));
    let (_, _, where_c) = family.generics.split_for_impl();
    let clone = quote!(::core::clone::Clone);
    let impl_g = impl_generics(family, &family.generics, None, None, &[]);
    let clone_impl_g = impl_generics(
        family,
        &family.generics,
        None,
        Some(&clone),
        &[Needs::Clone],
    );
    let widened = reinterpret_owned(&sub_ty, &sup_ty, quote!(value));
    quote! {
        impl #impl_g ::core::convert::From<#sub_ty> for #sup_ty #where_c {
            fn from(value: #sub_ty) -> Self {
                #check
                #widened
            }
        }
        impl #clone_impl_g ::core::convert::From<&#sub_ty> for #sup_ty #where_c {
            fn from(value: &#sub_ty) -> Self {
                <#sup_ty as ::core::convert::From<#sub_ty>>::from(value.clone())
            }
        }
    }
}

fn gen_as_upcast(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sub_name = &family.members[sub].name;
    let sup_name = &family.members[sup].name;
    let sub_ty = member_node(family, sub);
    let sup_ty = member_node(family, sup);
    let method = as_method_name(sup_name);
    let p = ptr_param();
    let check = layout_check(family, sub, sup, &quote!(#p));
    let (_, _, where_c) = family.generics.split_for_impl();
    let impl_g = impl_generics(family, &family.generics, None, None, &[]);
    let doc = format!(
        " Reinterpret this `{sub_name}` as a `{sup_name}` without copying.\n\n\
          Every `{sub_name}` is a valid `{sup_name}` and the two share an\n\
          identical layout, so this widening is a pure borrow — no allocation,\n\
          no walk. Prefer it over `{sup_name}::from(&self)` when a shared\n\
          reference suffices."
    );
    quote! {
        impl #impl_g #sub_ty #where_c {
            #[doc = #doc]
            #[must_use]
            pub fn #method(&self) -> &#sup_ty {
                #check
                unsafe { ::core::mem::transmute::<&#sub_ty, &#sup_ty>(self) }
            }
        }
    }
}

fn gen_narrow_reinterpret(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sub_name = &family.members[sub].name;
    let sup_name = &family.members[sup].name;
    let sub_ty = member_node(family, sub);
    let sup_ty = member_node(family, sup);
    let err = format_ident!("Not{}", sub_name);
    let vfn = enum_validator_name(family, sub, sup);
    let validators = gen_validators(family, sub, sup);
    let p = ptr_param();
    let check = layout_check(family, sub, sup, &quote!(#p));
    let (_, _, where_c) = family.generics.split_for_impl();
    let checked = [Needs::Read];
    let clone = quote!(::core::clone::Clone);
    let lifetime = quote!('a);
    let impl_g = impl_generics(family, &family.generics, None, None, &checked);
    let clone_impl_g = impl_generics(
        family,
        &family.generics,
        None,
        Some(&clone),
        &[Needs::Read, Needs::Clone],
    );
    let borrow_impl_g = impl_generics(family, &family.generics, Some(&lifetime), None, &checked);
    let narrowed = reinterpret_owned(&sup_ty, &sub_ty, quote!(value));
    let narrowed_clone = reinterpret_owned(&sup_ty, &sub_ty, quote!(value.clone()));
    let ref_doc = format!(
        " Narrow `&{sup_name}` to `&{sub_name}` without copying, if every nested\n\
          variant is representable in `{sub_name}`.\n\n\
          Walks once to validate, then reinterprets the borrow in place — no\n\
          allocation. The borrow-preserving analogue of the owned\n\
          `{sub_name}::try_from`; `Err` carries the offending variant."
    );
    quote! {
        #validators

        impl #impl_g ::core::convert::TryFrom<#sup_ty> for #sub_ty #where_c {
            type Error = #err;
            fn try_from(value: #sup_ty) -> ::core::result::Result<Self, #err> {
                #check
                #vfn(&value)?;
                ::core::result::Result::Ok(#narrowed)
            }
        }

        impl #clone_impl_g ::core::convert::TryFrom<&#sup_ty> for #sub_ty #where_c {
            type Error = #err;
            fn try_from(value: &#sup_ty) -> ::core::result::Result<Self, #err> {
                #check
                #vfn(value)?;
                ::core::result::Result::Ok(#narrowed_clone)
            }
        }

        #[doc = #ref_doc]
        impl #borrow_impl_g ::core::convert::TryFrom<&'a #sup_ty> for &'a #sub_ty #where_c {
            type Error = #err;
            fn try_from(value: &'a #sup_ty) -> ::core::result::Result<Self, #err> {
                #check
                #vfn(value)?;
                ::core::result::Result::Ok(unsafe {
                    ::core::mem::transmute::<&#sup_ty, &#sub_ty>(value)
                })
            }
        }
    }
}

fn gen_validators(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sup_ty = member_node(family, sup);
    let err = format_ident!("Not{}", &family.members[sub].name);
    let vfn = enum_validator_name(family, sub, sup);
    let body = validate_body(family, sub, sup);
    let (_, _, where_c) = family.generics.split_for_impl();
    let impl_g = impl_generics(family, &family.generics, None, None, &[Needs::Read]);
    let reachable = reachable_satellites(family, &family.members[sub]);
    let sats = family
        .satellites
        .iter()
        .filter(|sat| reachable.contains(&sat.name.to_string()))
        .map(|sat| gen_sat_validator(family, sub, sup, sat));
    quote! {
        fn #vfn #impl_g (value: &#sup_ty) -> ::core::result::Result<(), #err> #where_c {
            #body
        }
        #(#sats)*
    }
}

fn validate_body(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sup_name = &node_ident(&family.members[sup].name);
    let sub_includes = &family.members[sub].includes;
    let arms = member_variants(family, &family.members[sup]).map(|v| {
        validate_arm(
            family,
            sub,
            sup,
            sup_name,
            v,
            sub_includes.contains(&v.axis),
        )
    });
    quote! { match value { #(#arms),* } }
}

fn validate_arm(
    family: &Family,
    sub: usize,
    sup: usize,
    sup_name: &Ident,
    v: &MVariant,
    in_sub: bool,
) -> TokenStream {
    let id = &v.ident;
    if !in_sub {
        let name = id.to_string();
        let err = format_ident!("Not{}", &family.members[sub].name);
        let skip = match &v.fields {
            Fields::Unit => quote!(),
            Fields::Unnamed(_) => quote!((..)),
            Fields::Named(_) => quote!({ .. }),
        };
        return quote! {
            #sup_name::#id #skip => ::core::result::Result::Err(#err { variant: #name })
        };
    }
    match &v.fields {
        Fields::Unit => quote! { #sup_name::#id => ::core::result::Result::Ok(()) },
        Fields::Named(n) => {
            let mut binds = Vec::new();
            let mut checks = Vec::new();
            for f in &n.named {
                if contains_recursion(family, &f.ty) {
                    let fid = f.ident.as_ref().unwrap();
                    binds.push(quote!(#fid));
                    checks.push(validate_expr(family, sub, sup, &f.ty, quote!(#fid)));
                }
            }
            quote! {
                #sup_name::#id { #(#binds,)* .. } => { #(#checks?;)* ::core::result::Result::Ok(()) }
            }
        }
        Fields::Unnamed(u) => {
            let mut pats = Vec::new();
            let mut checks = Vec::new();
            for (i, f) in u.unnamed.iter().enumerate() {
                if contains_recursion(family, &f.ty) {
                    let b = format_ident!("f{}", i);
                    checks.push(validate_expr(family, sub, sup, &f.ty, quote!(#b)));
                    pats.push(quote!(#b));
                } else {
                    pats.push(quote!(_));
                }
            }
            quote! {
                #sup_name::#id ( #(#pats),* ) => { #(#checks?;)* ::core::result::Result::Ok(()) }
            }
        }
    }
}

fn validate_expr(
    family: &Family,
    sub: usize,
    sup: usize,
    ty: &Type,
    binding: TokenStream,
) -> TokenStream {
    if !contains_recursion(family, ty) {
        return quote! { ::core::result::Result::Ok(()) };
    }
    if let Some(id) = path_head(ty) {
        if *id == family.master_ident {
            let f = enum_validator_name(family, sub, sup);
            return quote! { #f(#binding) };
        }
        if let Some(sat) = family.satellites.iter().find(|s| s.name == *id) {
            let f = sat_validator_name(family, sub, sup, sat);
            return quote! { #f(#binding) };
        }
    }
    if let Some(inner) = boxed_slice_arg(ty) {
        let items = read_many(family, &binding);
        let e = validate_expr(family, sub, sup, inner, quote!(__v));
        return quote! { #items.iter().try_for_each(|__v| #e) };
    }
    if let Some(inner) = wrapper_arg(ty, "Box") {
        return validate_expr(family, sub, sup, inner, read_one(family, &binding));
    }
    if let Some(inner) = wrapper_arg(ty, "Option") {
        let e = validate_expr(family, sub, sup, inner, quote!(__v));
        return quote! {
            match #binding {
                ::core::option::Option::Some(__v) => #e,
                ::core::option::Option::None => ::core::result::Result::Ok(()),
            }
        };
    }
    if let Type::Tuple(t) = ty {
        let checks = t
            .elems
            .iter()
            .enumerate()
            .filter(|(_, et)| contains_recursion(family, et))
            .map(|(i, et)| {
                let idx = Index::from(i);
                validate_expr(family, sub, sup, et, quote!(&#binding.#idx))
            });
        return quote! { { #(#checks?;)* ::core::result::Result::Ok(()) } };
    }
    unsupported(ty)
}

fn gen_sat_validator(family: &Family, sub: usize, sup: usize, sat: &Satellite) -> TokenStream {
    let sup_sat = sat_node(family, sup, sat);
    let err = format_ident!("Not{}", &family.members[sub].name);
    let vfn = sat_validator_name(family, sub, sup, sat);
    let (_, _, where_c) = sat.generics.split_for_impl();
    let impl_g = impl_generics(family, &sat.generics, None, None, &[Needs::Read]);
    let checks = sat
        .fields
        .iter()
        .filter(|f| contains_recursion(family, &f.ty))
        .map(|f| {
            let fid = f.ident.as_ref().unwrap();
            validate_expr(family, sub, sup, &f.ty, quote!((&value.#fid)))
        });
    quote! {
        fn #vfn #impl_g (value: &#sup_sat) -> ::core::result::Result<(), #err> #where_c {
            #(#checks?;)*
            ::core::result::Result::Ok(())
        }
    }
}

pub(crate) fn reachable_satellites(family: &Family, member: &Member) -> HashSet<String> {
    let sat_names: HashSet<String> = family
        .satellites
        .iter()
        .map(|s| s.name.to_string())
        .collect();
    let collect = |ty: &dyn quote::ToTokens, out: &mut Vec<String>| {
        fn walk(ts: TokenStream, names: &HashSet<String>, out: &mut Vec<String>) {
            for tt in ts {
                match tt {
                    TokenTree::Ident(id) if names.contains(&id.to_string()) => {
                        out.push(id.to_string());
                    }
                    TokenTree::Group(g) => walk(g.stream(), names, out),
                    _ => {}
                }
            }
        }
        walk(quote!(#ty), &sat_names, out);
    };

    let mut work: Vec<String> = Vec::new();
    for v in &family.variants {
        if member.includes.contains(&v.axis) {
            collect(&v.fields, &mut work);
        }
    }
    let mut reached = HashSet::new();
    while let Some(name) = work.pop() {
        if reached.insert(name.clone())
            && let Some(sat) = family.satellites.iter().find(|s| s.name == name)
        {
            for f in &sat.fields {
                collect(&f.ty, &mut work);
            }
        }
    }
    reached
}

fn enum_validator_name(family: &Family, sub: usize, sup: usize) -> Ident {
    format_ident!(
        "__valid_{}_as_{}",
        snake_ident(&family.members[sup].name),
        snake_ident(&family.members[sub].name),
    )
}

fn sat_validator_name(family: &Family, sub: usize, sup: usize, sat: &Satellite) -> Ident {
    let sup_sat = satellite_name_for(&family.members[sup].name, &sat.name);
    let sub_sat = satellite_name_for(&family.members[sub].name, &sat.name);
    format_ident!(
        "__valid_{}_as_{}",
        snake_ident(&sup_sat),
        snake_ident(&sub_sat)
    )
}

fn plain_child(member: &Member) -> usize {
    member
        .child_member()
        .unwrap_or_else(|| unreachable!("comparable pairs exist only between plain members"))
}

fn subset(a: &[usize], b: &[usize]) -> bool {
    a.iter().all(|x| b.contains(x))
}

fn is_le(family: &Family, a: usize, b: usize) -> bool {
    let (ma, mb) = (&family.members[a], &family.members[b]);
    let (Some(ca), Some(cb)) = (ma.child_member(), mb.child_member()) else {
        return false;
    };
    subset(&ma.includes, &mb.includes)
        && subset(&family.members[ca].includes, &family.members[cb].includes)
}

fn comparable_pairs(family: &Family) -> Vec<(usize, usize)> {
    let n = family.members.len();
    let mut pairs = Vec::new();
    for sub in 0..n {
        for sup in 0..n {
            if sub != sup && is_le(family, sub, sup) {
                pairs.push((sub, sup));
            }
        }
    }
    pairs
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Own {
    Ref,
    Owned,
}

struct Cx<'a> {
    family: &'a Family,
    sub_child: usize,
    sup_child: usize,
    own: Own,
}

impl Cx<'_> {
    fn shallow(&self) -> bool {
        self.sub_child == self.sup_child
    }
}

fn gen_widen(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sub_ty = member_ty(family, sub);
    let sup_ty = member_ty(family, sup);
    let by_ref = widen_body(family, sub, sup, Own::Ref);
    let owned = widen_body(family, sub, sup, Own::Owned);
    let (impl_g, _, where_c) = family.generics.split_for_impl();
    let cloneable = with_clone_bounds(&family.generics);
    let (clone_impl_g, _, clone_where_c) = cloneable.split_for_impl();
    quote! {
        impl #clone_impl_g ::core::convert::From<&#sub_ty> for #sup_ty #clone_where_c {
            fn from(value: &#sub_ty) -> Self { #by_ref }
        }
        impl #impl_g ::core::convert::From<#sub_ty> for #sup_ty #where_c {
            fn from(value: #sub_ty) -> Self { #owned }
        }
    }
}

fn widen_body(family: &Family, sub: usize, sup: usize, own: Own) -> TokenStream {
    let sub_name = &family.members[sub].name;
    let sup_name = &family.members[sup].name;
    let cx = Cx {
        family,
        sub_child: plain_child(&family.members[sub]),
        sup_child: plain_child(&family.members[sup]),
        own,
    };
    let arms = member_variants(family, &family.members[sub])
        .map(|v| widen_arm(&cx, sub_name, sup_name, v));
    quote! { match value { #(#arms),* } }
}

fn gen_narrow(family: &Family, sub: usize, sup: usize) -> TokenStream {
    let sub_ty = member_ty(family, sub);
    let sup_ty = member_ty(family, sup);
    let err = format_ident!("Not{}", &family.members[sub].name);
    let by_ref = narrow_body(family, sub, sup, Own::Ref);
    let owned = narrow_body(family, sub, sup, Own::Owned);
    let (impl_g, _, where_c) = family.generics.split_for_impl();
    let cloneable = with_clone_bounds(&family.generics);
    let (clone_impl_g, _, clone_where_c) = cloneable.split_for_impl();
    quote! {
        impl #clone_impl_g ::core::convert::TryFrom<&#sup_ty> for #sub_ty #clone_where_c {
            type Error = #err;
            fn try_from(value: &#sup_ty) -> ::core::result::Result<Self, #err> { #by_ref }
        }
        impl #impl_g ::core::convert::TryFrom<#sup_ty> for #sub_ty #where_c {
            type Error = #err;
            fn try_from(value: #sup_ty) -> ::core::result::Result<Self, #err> { #owned }
        }
    }
}

fn narrow_body(family: &Family, sub: usize, sup: usize, own: Own) -> TokenStream {
    let sub_name = &family.members[sub].name;
    let sup_name = &family.members[sup].name;
    let err = format_ident!("Not{}", sub_name);
    let sub_includes = &family.members[sub].includes;
    let cx = Cx {
        family,
        sub_child: plain_child(&family.members[sub]),
        sup_child: plain_child(&family.members[sup]),
        own,
    };
    let arms = member_variants(family, &family.members[sup]).map(|v| {
        narrow_arm(
            &cx,
            sub_name,
            sup_name,
            &err,
            v,
            sub_includes.contains(&v.axis),
        )
    });
    quote! { match value { #(#arms),* } }
}

fn widen_arm(cx: &Cx, sub: &Ident, sup: &Ident, v: &MVariant) -> TokenStream {
    let id = &v.ident;
    let (pat, body) = arm_fields(v, |fty, bind| field_widen(cx, fty, bind));
    quote! { #sub::#id #pat => #sup::#id #body }
}

fn narrow_arm(
    cx: &Cx,
    sub: &Ident,
    sup: &Ident,
    err: &Ident,
    v: &MVariant,
    in_sub: bool,
) -> TokenStream {
    let id = &v.ident;
    if !in_sub {
        let name = id.to_string();
        let skip = match &v.fields {
            Fields::Unit => quote!(),
            Fields::Unnamed(_) => quote!((..)),
            Fields::Named(_) => quote!({ .. }),
        };
        return quote! {
            #sup::#id #skip => ::core::result::Result::Err(#err { variant: #name })
        };
    }
    let (pat, body) = arm_fields(v, |fty, bind| field_narrow(cx, fty, bind));
    quote! { #sup::#id #pat => ::core::result::Result::Ok(#sub::#id #body) }
}

fn arm_fields(
    v: &MVariant,
    mut conv: impl FnMut(&Type, TokenStream) -> TokenStream,
) -> (TokenStream, TokenStream) {
    match &v.fields {
        Fields::Unit => (quote!(), quote!()),
        Fields::Unnamed(u) => {
            let binds: Vec<Ident> = (0..u.unnamed.len())
                .map(|i| format_ident!("f{}", i))
                .collect();
            let convs: Vec<TokenStream> = u
                .unnamed
                .iter()
                .zip(&binds)
                .map(|(f, b)| conv(&f.ty, quote!(#b)))
                .collect();
            (quote!( ( #(#binds),* ) ), quote!( ( #(#convs),* ) ))
        }
        Fields::Named(n) => {
            let names: Vec<&Ident> = n.named.iter().filter_map(|f| f.ident.as_ref()).collect();
            let binds: Vec<Ident> = (0..names.len()).map(|i| format_ident!("f{}", i)).collect();
            let convs: Vec<TokenStream> = n
                .named
                .iter()
                .zip(&binds)
                .map(|(f, b)| conv(&f.ty, quote!(#b)))
                .collect();
            (
                quote!( { #(#names: #binds),* } ),
                quote!( { #(#names: #convs),* } ),
            )
        }
    }
}

fn field_widen(cx: &Cx, ty: &Type, binding: TokenStream) -> TokenStream {
    if cx.shallow() || !contains_recursion(cx.family, ty) {
        keep(cx.own, binding)
    } else {
        widen_expr(cx, ty, binding)
    }
}

fn field_narrow(cx: &Cx, ty: &Type, binding: TokenStream) -> TokenStream {
    if cx.shallow() || !contains_recursion(cx.family, ty) {
        keep(cx.own, binding)
    } else {
        let e = narrow_expr(cx, ty, binding);
        quote! { (#e)? }
    }
}

fn keep(own: Own, binding: TokenStream) -> TokenStream {
    match own {
        Own::Ref => quote! { (#binding).clone() },
        Own::Owned => binding,
    }
}

fn widen_expr(cx: &Cx, ty: &Type, binding: TokenStream) -> TokenStream {
    if !contains_recursion(cx.family, ty) {
        return keep(cx.own, binding);
    }
    if let Some(target) = terminal_target(cx, ty, cx.sup_child) {
        return quote! { #target::from(#binding) };
    }
    if let Some(inner) = boxed_slice_arg(ty) {
        let iter = iter(cx.own);
        let e = widen_expr(cx, inner, quote!(__v));
        return quote! { #binding.#iter().map(|__v| #e).collect() };
    }
    if let Some(inner) = wrapper_arg(ty, "Box") {
        let e = widen_expr(cx, inner, deref(cx.own, &binding));
        return quote! { ::std::boxed::Box::new(#e) };
    }
    if let Some(inner) = wrapper_arg(ty, "Option") {
        let opt = opt_map(cx.own);
        let e = widen_expr(cx, inner, quote!(__v));
        return quote! { #binding #opt.map(|__v| #e) };
    }
    if let Type::Tuple(t) = ty {
        let binds = tuple_binds(t);
        let parts = t
            .elems
            .iter()
            .zip(&binds)
            .map(|(et, b)| widen_expr(cx, et, quote!(#b)));
        return quote! {{
            let ( #(#binds,)* ) = #binding;
            ( #(#parts,)* )
        }};
    }
    unsupported(ty)
}

fn narrow_expr(cx: &Cx, ty: &Type, binding: TokenStream) -> TokenStream {
    if !contains_recursion(cx.family, ty) {
        let kept = keep(cx.own, binding);
        return quote! { ::core::result::Result::Ok(#kept) };
    }
    if let Some(target) = terminal_target(cx, ty, cx.sub_child) {
        return quote! { #target::try_from(#binding) };
    }
    if let Some(inner) = boxed_slice_arg(ty) {
        let iter = iter(cx.own);
        let e = narrow_expr(cx, inner, quote!(__v));
        return quote! {
            #binding.#iter().map(|__v| #e).collect::<::core::result::Result<::std::boxed::Box<[_]>, _>>()
        };
    }
    if let Some(inner) = wrapper_arg(ty, "Box") {
        let e = narrow_expr(cx, inner, deref(cx.own, &binding));
        return quote! { (#e).map(::std::boxed::Box::new) };
    }
    if let Some(inner) = wrapper_arg(ty, "Option") {
        let opt = opt_map(cx.own);
        let e = narrow_expr(cx, inner, quote!(__v));
        return quote! { #binding #opt.map(|__v| #e).transpose() };
    }
    if let Type::Tuple(t) = ty {
        return narrow_tuple(cx, t, &binding);
    }
    unsupported(ty)
}

fn narrow_tuple(cx: &Cx, t: &syn::TypeTuple, binding: &TokenStream) -> TokenStream {
    let binds = tuple_binds(t);
    let (converted, kept): (Vec<_>, Vec<_>) = t
        .elems
        .iter()
        .zip(&binds)
        .partition(|(et, _)| contains_recursion(cx.family, et));
    let kept = kept.into_iter().map(|(_, b)| {
        let value = keep(cx.own, quote!(#b));
        quote! { let #b = #value; }
    });
    let built = quote! {{
        #(#kept)*
        ::core::result::Result::Ok(( #(#binds,)* ))
    }};
    let body = converted.into_iter().rev().fold(built, |rest, (et, b)| {
        let e = narrow_expr(cx, et, quote!(#b));
        quote! {
            match #e {
                ::core::result::Result::Ok(#b) => #rest,
                ::core::result::Result::Err(__e) => ::core::result::Result::Err(__e),
            }
        }
    });
    quote! {{
        let ( #(#binds,)* ) = #binding;
        #body
    }}
}

fn tuple_binds(t: &syn::TypeTuple) -> Vec<Ident> {
    (0..t.elems.len())
        .map(|i| format_ident!("__t{i}"))
        .collect()
}

fn deref(own: Own, binding: &TokenStream) -> TokenStream {
    match own {
        Own::Ref => quote!(&**#binding),
        Own::Owned => quote!(*#binding),
    }
}

fn iter(own: Own) -> TokenStream {
    match own {
        Own::Ref => quote!(iter),
        Own::Owned => quote!(into_iter),
    }
}

fn opt_map(own: Own) -> TokenStream {
    match own {
        Own::Ref => quote!(.as_ref()),
        Own::Owned => quote!(),
    }
}

fn terminal_target(cx: &Cx, ty: &Type, child: usize) -> Option<Ident> {
    let id = path_head(ty)?;
    let child_name = &cx.family.members[child].name;
    if *id == cx.family.master_ident {
        Some(child_name.clone())
    } else {
        let sat = cx.family.satellites.iter().find(|s| s.name == *id)?;
        Some(satellite_name_for(child_name, &sat.name))
    }
}

fn gen_sat(family: &Family, sub: usize, sup: usize, sat: &Satellite) -> TokenStream {
    let sub_sat = sat_ty(family, sub, sat);
    let sup_sat = sat_ty(family, sup, sat);
    let err = format_ident!("Not{}", &family.members[sub].name);
    let sizes = layout_assert(&sub_sat, &sup_sat);
    let refs = &family.pointers;
    let trees = sat
        .fields
        .iter()
        .any(|f| contains_recursion(family, &f.ty))
        .then(|| layout_check(family, sub, sup, &quote!(#refs::Boxed)));
    let check = quote!(const { #sizes } #trees);
    let narrow_ref = sat_narrow_body(family, sub, sup, sat, Own::Ref);
    let narrow_owned = sat_narrow_body(family, sub, sup, sat, Own::Owned);
    let (impl_g, _, where_c) = sat.generics.split_for_impl();
    let cloneable = with_clone_bounds(&sat.generics);
    let (clone_impl_g, _, clone_where_c) = cloneable.split_for_impl();
    let widened = reinterpret_owned(&sub_sat, &sup_sat, quote!(value));
    quote! {
        impl #clone_impl_g ::core::convert::From<&#sub_sat> for #sup_sat #clone_where_c {
            fn from(value: &#sub_sat) -> Self {
                <#sup_sat as ::core::convert::From<#sub_sat>>::from(value.clone())
            }
        }
        impl #impl_g ::core::convert::From<#sub_sat> for #sup_sat #where_c {
            fn from(value: #sub_sat) -> Self {
                #check
                #widened
            }
        }
        impl #clone_impl_g ::core::convert::TryFrom<&#sup_sat> for #sub_sat #clone_where_c {
            type Error = #err;
            fn try_from(value: &#sup_sat) -> ::core::result::Result<Self, #err> { #narrow_ref }
        }
        impl #impl_g ::core::convert::TryFrom<#sup_sat> for #sub_sat #where_c {
            type Error = #err;
            fn try_from(value: #sup_sat) -> ::core::result::Result<Self, #err> { #narrow_owned }
        }
    }
}

fn sat_narrow_body(
    family: &Family,
    sub: usize,
    sup: usize,
    sat: &Satellite,
    own: Own,
) -> TokenStream {
    let sub_sat = satellite_name_for(&family.members[sub].name, &sat.name);
    let cx = Cx {
        family,
        sub_child: sub,
        sup_child: sup,
        own,
    };
    let fields = sat.fields.iter().map(|f| {
        let fid = f.ident.as_ref().unwrap();
        let e = field_narrow(&cx, &f.ty, value_field(own, fid));
        quote!( #fid: #e )
    });
    quote! { ::core::result::Result::Ok(#sub_sat { #(#fields),* }) }
}

fn value_field(own: Own, fid: &Ident) -> TokenStream {
    match own {
        Own::Ref => quote!((&value.#fid)),
        Own::Owned => quote!(value.#fid),
    }
}

fn gen_error(member: &Ident) -> TokenStream {
    let err = format_ident!("Not{}", member);
    let msg = format!("`{{}}` is not a valid `{member}`");
    let doc = format!(
        " Error returned when a value cannot narrow to [`{member}`]: it records,\
         \n by name, the variant that has no representation in `{member}`."
    );
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct #err {
            pub variant: &'static str,
        }

        impl ::core::fmt::Display for #err {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                ::core::write!(f, #msg, self.variant)
            }
        }

        impl ::std::error::Error for #err {}
    }
}

fn gen_error_bridge(family: &Family, child: usize, member: usize) -> TokenStream {
    let from = format_ident!("Not{}", &family.members[child].name);
    let to = format_ident!("Not{}", &family.members[member].name);
    quote! {
        impl ::core::convert::From<#from> for #to {
            fn from(e: #from) -> Self {
                #to { variant: e.variant }
            }
        }
    }
}

pub(crate) fn path_head(ty: &Type) -> Option<&Ident> {
    let Type::Path(p) = ty else { return None };
    if p.qself.is_some() || p.path.segments.len() != 1 {
        return None;
    }
    Some(&p.path.segments[0].ident)
}

pub(crate) fn boxed_slice_arg(ty: &Type) -> Option<&Type> {
    match wrapper_arg(ty, "Box")? {
        Type::Slice(slice) => Some(&slice.elem),
        _ => None,
    }
}

pub(crate) fn wrapper_arg<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(p) = ty else { return None };
    let seg = p.path.segments.last()?;
    if seg.ident != wrapper {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &seg.arguments else {
        return None;
    };
    args.args.iter().find_map(|a| match a {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

pub(crate) fn contains_recursion(family: &Family, ty: &Type) -> bool {
    fn walk(ts: TokenStream, names: &HashSet<String>) -> bool {
        ts.into_iter().any(|tt| match tt {
            TokenTree::Ident(id) => names.contains(&id.to_string()),
            TokenTree::Group(g) => walk(g.stream(), names),
            _ => false,
        })
    }
    let mut names = HashSet::new();
    names.insert(family.master_ident.to_string());
    for s in &family.satellites {
        names.insert(s.name.to_string());
    }
    walk(quote!(#ty), &names)
}

pub(crate) fn unsupported(ty: &Type) -> TokenStream {
    let shown = quote!(#ty).to_string();
    let msg = format!("ty_family: unsupported field shape `{shown}`");
    quote! { ::core::compile_error!(#msg) }
}
