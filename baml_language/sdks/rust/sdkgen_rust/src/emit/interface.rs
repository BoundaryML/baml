//! A BAML interface that a typed projection names (`T.Item`): a trait with
//! its associated types, and an `impl` per implementation whose types this
//! SDK has.
//!
//! ```text
//! pub trait Source { type Item: crate::baml_bridge::BamlValue; }
//! impl Source for crate::TextSource { type Item = ::std::string::String; }
//! impl<V: crate::baml_bridge::BamlValue> Source for crate::Boxed<V> { type Item = V; }
//! ```

use baml_sdkgen_types::{Function, Interface, Name, SkipWarning, Symbol, Ty};
use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    idents,
    names::{Binding, CallableId},
    translate_ty,
    translate_ty::TyCtx,
};

pub(crate) fn emit(
    name: &Name,
    interface: &Interface,
    ctx: &TyCtx<'_>,
) -> (TokenStream, Vec<SkipWarning>) {
    let analysis = ctx.analysis;
    let mut warnings: Vec<SkipWarning> = Vec::new();
    let local = name.is_local();
    let trait_ident = idents::ident(analysis.names.type_name(name));
    let doc = format!(
        " The BAML interface `{}`: its associated types, so a generic function \
         can return `T::{}` for the `T` it is called with.",
        name.name(),
        interface
            .associated_types
            .first()
            .map_or("Item", |assoc| assoc.name.as_str())
    );
    let native = analysis.backend == crate::Backend::Native;
    let associated = interface.associated_types.iter().map(|assoc| {
        let ident = idents::ident(assoc.name.as_str());
        // Natively the trait's methods return `Send` futures holding them.
        if native {
            quote! { type #ident: crate::baml_bridge::BamlValue + ::std::marker::Send + ::std::marker::Sync; }
        } else {
            quote! { type #ident: crate::baml_bridge::BamlValue; }
        }
    });
    let impls: Vec<_> = interface
        .implementations
        .iter()
        .enumerate()
        .filter_map(|(index, implementation)| {
            let params: Vec<String> = implementation
                .generic_params
                .iter()
                .map(ToString::to_string)
                .collect();
            let impl_ctx = TyCtx {
                analysis,
                unions: ctx.unions,
                leaf: ctx.leaf,
                fallback_leaves: &[],
                boxing_for: None,
                generic_params: &params,
            };
            // An implementor this SDK has no type for (a skipped class) gets no
            // `impl`: a function cannot be called with it anyway.
            // The native back end has no type for a class the bridge stands in
            // for (streams, prompts): no `impl` for it.
            if analysis.backend == crate::Backend::Native
                && crate::native::check(&implementation.for_ty, analysis).is_err()
            {
                return None;
            }
            // `uint8array` (`Vec<u8>`) and `T[]` (`Vec<T>`) share Rust's `Vec`
            // carrier, so an interface implemented for both (such as
            // `baml.ops.Equals`) fails coherence (E0119): keep the generic
            // `Vec<T>` impl and drop narrower concrete `Vec` impls that
            // overlap it.
            let overlaps_generic_vec = match &implementation.for_ty {
                Ty::Uint8Array if !native => true,
                Ty::List(inner) => !matches!(inner.as_ref(), Ty::TypeVar(_)),
                _ => false,
            } && interface.implementations.iter().any(|other| {
                matches!(&other.for_ty, Ty::List(inner) if matches!(inner.as_ref(), Ty::TypeVar(_)))
                    && other.interface_args.len() == implementation.interface_args.len()
            });
            if overlaps_generic_vec {
                return None;
            }
            let for_ty = if native {
                crate::bridge3::ref_ty(&implementation.for_ty, &impl_ctx).ok()?
            } else {
                translate_ty::translate(&implementation.for_ty, &impl_ctx).ok()?
            };
            let bindings = interface
                .associated_types
                .iter()
                .map(|assoc| {
                    let ident = idents::ident(assoc.name.as_str());
                    // The implementation's binding, else the interface's default.
                    let bound = implementation
                        .associated_types
                        .iter()
                        .find(|(n, _)| *n == assoc.name)
                        .map(|(_, ty)| ty)
                        .or(assoc.default.as_ref())?;
                    let ty = if native {
                        crate::bridge3::ref_ty(bound, &impl_ctx).ok()?
                    } else {
                        translate_ty::translate(bound, &impl_ctx).ok()?
                    };
                    Some(quote! { type #ident = #ty; })
                })
                .collect::<Option<Vec<_>>>()?;
            let generics = if params.is_empty() {
                TokenStream::new()
            } else {
                // `Send + Sync`: the trait's async methods return `Send`
                // futures, which borrow the implementor.
                let decls = params.iter().map(|p| {
                    let ident = idents::ident(p);
                    if analysis.backend == crate::Backend::Native {
                        quote! { #ident: crate::baml_bridge::BamlValue + ::std::marker::Send + ::std::marker::Sync }
                    } else {
                        quote! { #ident: crate::baml_bridge::BamlValue }
                    }
                });
                quote! { <#(#decls),*> }
            };
            let trait_args = if implementation.interface_args.is_empty() {
                TokenStream::new()
            } else {
                let args = implementation
                    .interface_args
                    .iter()
                    .map(|a| {
                        if native {
                            crate::bridge3::ref_ty(a, &impl_ctx).ok()
                        } else {
                            translate_ty::translate(a, &impl_ctx).ok()
                        }
                    })
                    .collect::<Option<Vec<_>>>()?;
                quote! { <#(#args),*> }
            };
            let header = quote! { impl #generics #trait_ident #trait_args for #for_ty };
            Some((header, bindings, params, index))
        })
        .collect();
    let trait_params: Vec<proc_macro2::Ident> = interface
        .generic_params
        .iter()
        .map(|p| idents::ident(p.as_str()))
        .collect();
    let trait_generics = if trait_params.is_empty() {
        TokenStream::new()
    } else {
        quote! { <#(#trait_params: crate::baml_bridge::BamlValue),*> }
    };
    // The interface's methods, with its own signatures: `Self` the
    // implementor, its parameters the trait's.
    let mut scope: Vec<String> = vec!["Self".to_string()];
    scope.extend(interface.generic_params.iter().map(ToString::to_string));
    // Collect the leaves of implementing classes in deterministic order so
    // interface method union types whose synthesized enum lives in an
    // implementing class's leaf resolve to that same enum path instead of
    // silently dropping the method.
    let mut impl_leaves: Vec<Vec<String>> = Vec::new();
    for implementation in &interface.implementations {
        if let Ty::Class(class_name, _) = &implementation.for_ty {
            let class_leaf = analysis.names.module_path(class_name).to_vec();
            if class_leaf != ctx.leaf && !impl_leaves.contains(&class_leaf) {
                impl_leaves.push(class_leaf);
            }
        }
    }
    let trait_ctx = TyCtx {
        analysis,
        unions: ctx.unions,
        leaf: ctx.leaf,
        fallback_leaves: &impl_leaves,
        boxing_for: None,
        generic_params: &scope,
    };
    let mut declared: Vec<(String, TokenStream)> = Vec::new();
    // The interface's methods are the native back end's (the bridge back end
    // does not call implementation methods).
    for method in interface.methods.iter().filter(|_| native) {
        let function = as_self(&method.function, &interface.self_param);
        // The native back end's own limits apply to the trait's methods too.
        let fqn = format!("{}.{}", name_text(name_of(interface)), method.function.name);
        if crate::native::function_skip(&function, true, true, false, analysis).is_some() {
            continue;
        }
        let sig = match signature(&function, method.is_instance, &trait_ctx) {
            Ok(Some(sig)) => sig,
            Ok(None) => continue,
            Err(reason) => {
                warnings.push(SkipWarning { fqn, local, reason });
                continue;
            }
        };
        let method_name = method.function.name.to_string();
        let method_ident = idents::ident(analysis.names.interface_method(name, &method_name));
        let Signature {
            receiver,
            params,
            args,
            result,
        } = &sig;
        let unavailable = format!(
            "`{method_name}` of `{}` is not available natively for this type",
            name_text(name_of(interface))
        );
        let method_doc = format!(" `{method_name}`, with the interface's signature.");
        let method_tokens = match analysis.client_mode {
            crate::ClientMode::Async => quote! {
                #[doc = #method_doc]
                fn #method_ident(#receiver #(#params),*) -> impl ::std::future::Future<Output = #result> + ::std::marker::Send {
                    let _ = (#(#args,)*);
                    ::std::future::ready(::std::result::Result::Err(crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(#unavailable))))
                }
            },
            crate::ClientMode::Sync => quote! {
                #[doc = #method_doc]
                fn #method_ident(#receiver #(#params),*) -> #result {
                    let _ = (#(#args,)*);
                    ::std::result::Result::Err(crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(#unavailable)))
                }
            },
        };
        declared.push((method_name, method_tokens));
    }
    let declared_names: Vec<&str> = declared.iter().map(|(n, _)| n.as_str()).collect();
    let declared_methods = declared.iter().map(|(_, t)| t);
    let prelude_note = if matches!(
        name.name().as_str(),
        "Into"
            | "From"
            | "Iterator"
            | "IntoIterator"
            | "Clone"
            | "Default"
            | "Drop"
            | "Eq"
            | "Ord"
            | "PartialEq"
            | "PartialOrd"
            | "Send"
            | "Sync"
            | "Sized"
            | "ToString"
            | "AsRef"
            | "AsMut"
            | "Extend"
            | "Fn"
            | "FnMut"
            | "FnOnce"
    ) {
        format!(
            " Rust's prelude has a `{0}` too: call through this one by its path, \
             `<T as crate::...::{0}>::method(&value)`, or import it under another name \
             (`use ... as Baml{0};`).",
            name.name()
        )
    } else {
        String::new()
    };
    let method_doc = format!(
        " Each method is the interface's (BAML's `value.upcast<{}>().method()`): a plain \
         method of a class is also an inherent method, needing no import.{prelude_note}",
        name_text(name_of(interface))
    );
    let supertraits = if native {
        quote! { : ::std::marker::Sized + ::std::marker::Send + ::std::marker::Sync }
    } else {
        TokenStream::new()
    };
    let impls = impls.into_iter().map(|(header, bindings, params, index)| {
        // The forwarders of this implementation: one per declared method it
        // has a hidden binding for.
        let forwarders = trait_impl_methods(name, index, &params, &declared_names, ctx);
        quote! {
            #header {
                #(#bindings)*
                #(#forwarders)*
            }
        }
    });
    (
        quote! {
            #[doc = #doc]
            #[doc = ""]
            #[doc = #method_doc]
            pub trait #trait_ident #trait_generics #supertraits {
                #(#associated)*
                #(#declared_methods)*
            }
            #(#impls)*
        },
        warnings,
    )
}

/// A method's signature as a trait or a forwarder states it.
struct Signature {
    receiver: TokenStream,
    params: Vec<TokenStream>,
    args: Vec<proc_macro2::Ident>,
    result: TokenStream,
}

/// The signature of `function` in `ctx`:
/// - `Ok(None)` when the trait intentionally omits the method shape (method's
///   own type parameters or a callback parameter);
/// - `Err(reason)` when translating the method's parameter, return, or throws
///   types fails, so the caller reports a skip warning rather than dropping it
///   silently.
fn signature(
    function: &Function,
    is_instance: bool,
    ctx: &TyCtx<'_>,
) -> Result<Option<Signature>, String> {
    if !function.generic_params.is_empty()
        || function
            .arguments
            .iter()
            .any(|a| matches!(a.ty, Ty::Function { .. }))
    {
        return Ok(None);
    }
    let visible: Vec<_> = function.arguments.iter().collect();
    let param_names = ctx
        .analysis
        .names
        .allocate_params(visible.iter().map(|a| &a.name));
    let mut params = Vec::with_capacity(visible.len());
    let mut args = Vec::with_capacity(visible.len());
    let native = ctx.analysis.backend == crate::Backend::Native;
    for argument in visible {
        let ident = idents::ident(&param_names[&argument.name]);
        let ty = if native {
            crate::bridge3::ref_ty(&argument.ty, ctx).map_err(|u| u.reason)?
        } else {
            translate_ty::translate(&argument.ty, ctx).map_err(|u| u.reason)?
        };
        params.push(quote! { #ident: #ty });
        args.push(ident);
    }
    let ret = if native {
        crate::bridge3::ref_ty(&function.return_type, ctx).map_err(|u| u.reason)?
    } else {
        translate_ty::translate(&function.return_type, ctx).map_err(|u| u.reason)?
    };
    let throws = match &function.throws {
        None => quote! { ::core::convert::Infallible },
        Some(ty) if native => crate::bridge3::ref_throws_ty(ty, ctx).map_err(|u| u.reason)?,
        Some(ty) => translate_ty::translate_throws(ty, ctx).map_err(|u| u.reason)?,
    };
    Ok(Some(Signature {
        receiver: if is_instance {
            quote! { &self, }
        } else {
            TokenStream::new()
        },
        params,
        args,
        result: quote! { ::std::result::Result<#ret, crate::baml_bridge::Error<#throws>> },
    }))
}

fn name_of(interface: &Interface) -> &Name {
    &interface.name
}

fn name_text(name: &Name) -> String {
    crate::native::library_name(name)
}

/// `function` with the interface's own `Self` spelled `Self`.
fn as_self(function: &Function, self_param: &baml_base::Name) -> Function {
    fn ty(t: &Ty, self_param: &baml_base::Name) -> Ty {
        match t {
            Ty::TypeVar(p) if p.name() == self_param => Ty::TypeVar(
                baml_sdkgen_types::ParamTy::new(p.index(), baml_base::Name::new("Self")),
            ),
            _ => t.map_children(&mut |c| ty(c, self_param)),
        }
    }
    Function {
        arguments: function
            .arguments
            .iter()
            .map(|a| baml_sdkgen_types::FunctionArgument {
                ty: ty(&a.ty, self_param),
                ..a.clone()
            })
            .collect(),
        return_type: ty(&function.return_type, self_param),
        throws: function.throws.as_ref().map(|t| ty(t, self_param)),
        ..function.clone()
    }
}

/// One implementation's trait methods: each declared method it has a
/// hidden binding for calls that binding (made from the interface's method
/// instantiated for the class, so the signatures agree).
fn trait_impl_methods(
    interface: &Name,
    index: usize,
    params: &[String],
    declared: &[&str],
    ctx: &TyCtx<'_>,
) -> Vec<TokenStream> {
    let analysis = ctx.analysis;
    let Some(Symbol::Interface(table)) = analysis.pool().get(interface) else {
        return Vec::new();
    };
    let Some(implementation) = table.implementations.get(index) else {
        return Vec::new();
    };
    let Ty::Class(class, _) = &implementation.for_ty else {
        return Vec::new();
    };
    let Some(entry) = analysis.interface_traits.get(interface).and_then(|impls| {
        impls.iter().find(|t| {
            t.class == *class
                && t.interface_args.len() == implementation.interface_args.len()
                && t.index == index
        })
    }) else {
        return Vec::new();
    };
    let Some(Symbol::Class(class_symbol)) = analysis.pool().get(class) else {
        return Vec::new();
    };
    let class_params: Vec<String> = class_symbol
        .generic_params
        .iter()
        .map(ToString::to_string)
        .collect();
    if class_params.len() != params.len() {
        return Vec::new();
    }
    let param_rename: std::collections::HashMap<String, baml_base::Name> = if class_params == params
    {
        std::collections::HashMap::new()
    } else {
        class_params
            .iter()
            .zip(params.iter())
            .map(|(from, to)| (from.clone(), baml_base::Name::new(to)))
            .collect()
    };
    let class_leaf = analysis.names.module_path(class);
    let iface_fallback = [ctx.leaf.to_vec()];
    let class_ctx = TyCtx {
        analysis,
        unions: ctx.unions,
        leaf: class_leaf,
        fallback_leaves: &iface_fallback,
        boxing_for: None,
        generic_params: params,
    };
    let mut out = Vec::new();
    for (short, hidden) in &entry.methods {
        if !declared.contains(&short.as_str()) {
            continue;
        }
        let (is_instance, function) = match class_symbol
            .instance_methods
            .iter()
            .find(|m| m.name.as_str() == hidden)
        {
            Some(f) => (true, f),
            None => match class_symbol
                .static_methods
                .iter()
                .find(|m| m.name.as_str() == hidden)
            {
                Some(f) => (false, f),
                None => continue,
            },
        };
        if crate::native::function_skip(function, true, true, !class_params.is_empty(), analysis)
            .is_some()
        {
            continue;
        }
        let renamed_fn;
        let sig_fn = if param_rename.is_empty() {
            function
        } else {
            renamed_fn = rename_function_type_vars(function, &param_rename);
            &renamed_fn
        };
        let Ok(Some(Signature {
            receiver,
            params,
            args,
            result,
        })) = signature(sig_fn, is_instance, &class_ctx)
        else {
            continue;
        };
        let callable = CallableId::Method {
            class: class.clone(),
            method: baml_base::Name::new(hidden),
        };
        let Some(hidden_direct) = analysis.names.binding_if_any(&callable, Binding::Direct) else {
            continue;
        };
        let hidden_direct = idents::ident(hidden_direct);
        let target = if is_instance {
            quote! { self. }
        } else {
            quote! { Self:: }
        };
        let method_ident = idents::ident(analysis.names.interface_method(interface, short));
        match analysis.client_mode {
            crate::ClientMode::Async => out.push(quote! {
                fn #method_ident(#receiver #(#params),*) -> impl ::std::future::Future<Output = #result> + ::std::marker::Send {
                    #target #hidden_direct(#(#args),*)
                }
            }),
            crate::ClientMode::Sync => out.push(quote! {
                fn #method_ident(#receiver #(#params),*) -> #result {
                    #target #hidden_direct(#(#args),*)
                }
            }),
        }
    }
    out
}

fn rename_ty_vars(ty: &Ty, rename: &std::collections::HashMap<String, baml_base::Name>) -> Ty {
    match ty {
        Ty::TypeVar(p) => match rename.get(p.name().as_str()) {
            Some(new_name) => {
                Ty::TypeVar(baml_sdkgen_types::ParamTy::new(p.index(), new_name.clone()))
            }
            None => ty.clone(),
        },
        _ => ty.map_children(&mut |child| rename_ty_vars(child, rename)),
    }
}

fn rename_function_type_vars(
    f: &baml_sdkgen_types::Function,
    rename: &std::collections::HashMap<String, baml_base::Name>,
) -> baml_sdkgen_types::Function {
    let mut out = f.clone();
    for arg in &mut out.arguments {
        arg.ty = rename_ty_vars(&arg.ty, rename);
    }
    out.return_type = rename_ty_vars(&out.return_type, rename);
    if let Some(throws) = &mut out.throws {
        *throws = rename_ty_vars(throws, rename);
    }
    out
}
