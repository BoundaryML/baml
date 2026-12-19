use baml_sdkgen_types::{ClassCrossing, Function, Name};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{
    SkipWarning, idents,
    names::{Binding, CallableId},
    translate_ty::{self, TyCtx},
    wire_ty,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receiver {
    None,
    RefSelf,
}

pub(crate) fn emit(
    name: &Name,
    function: &Function,
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    let fqn = name.to_string();
    if name.name().as_str().contains('$') {
        return Err(SkipWarning::new(
            name,
            "legacy `$` companion functions are not emitted; callable companions use `@`",
        ));
    }
    emit_binding(
        &fqn,
        name.is_local(),
        &CallableId::Function(name.clone()),
        function,
        Receiver::None,
        &[],
        ctx,
    )
}

pub(crate) fn emit_method(
    class_name: &Name,
    method: &Function,
    receiver: Receiver,
    class_params: &[String],
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    let method_name = method.name.as_str();
    let fqn = format!("{class_name}.{method_name}");
    if method_name.contains('$') {
        return Err(SkipWarning::member(
            class_name,
            method_name,
            "legacy `$` companion methods are not emitted; callable companions use `@`",
        ));
    }
    emit_binding(
        &fqn,
        class_name.is_local(),
        &CallableId::Method {
            class: class_name.clone(),
            method: method.name.clone(),
        },
        method,
        receiver,
        class_params,
        ctx,
    )
}

fn emit_binding(
    fqn: &str,
    local: bool,
    callable: &CallableId,
    function: &Function,
    receiver: Receiver,
    class_params: &[String],
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    let skip = |reason: String| SkipWarning {
        fqn: fqn.to_string(),
        local,
        reason,
    };

    let own_params: Vec<String> = function
        .generic_params
        .iter()
        .map(|param| param.as_str().to_string())
        .collect();
    debug_assert!(
        own_params.iter().all(|own| !class_params.contains(own)),
        "method type param shadows a class type param in {fqn}"
    );
    let effect_params = collect_effect_params(function, class_params, &own_params);
    let translation_scope: Vec<String> = class_params
        .iter()
        .chain(&own_params)
        .chain(&effect_params)
        .cloned()
        .collect();
    let type_args_scope: Vec<String> = class_params.iter().chain(&own_params).cloned().collect();
    let gctx = TyCtx {
        generic_params: translation_scope.as_slice(),
        ..*ctx
    };
    let host_arguments: Vec<_> = function
        .arguments
        .iter()
        .filter(|argument| !argument.injected)
        .collect();
    let names = &ctx.analysis.names;
    let param_names: Vec<&str> = host_arguments
        .iter()
        .map(|argument| names.param(callable, &argument.name))
        .collect();

    let ret = translate_ty::translate(&function.return_type, &gctx)
        .map_err(|u| skip(format!("return: {}", u.reason)))?;
    let throws = match &function.throws {
        None => quote! { ::core::convert::Infallible },
        Some(ty) => translate_ty::translate_throws(ty, &gctx)
            .map_err(|u| skip(format!("throws contract: {}", u.reason)))?,
    };

    let own_type_var = wire_ty::own_type_var(&translation_scope);
    let declared = |ty: &baml_sdkgen_types::Ty| wire_ty::wire_ty(ty, &gctx, &own_type_var);
    let callback_type_var = |name: &str| {
        if effect_params.iter().any(|param| param == name) {
            Some(quote! {
                ::baml_bridge::baml_value::internal::leaf_ty(
                    ::baml_bridge::wire::baml_ty::Ty::Unknown(::baml_bridge::wire::BamlTyUnknown {}),
                )
            })
        } else {
            own_type_var(name)
        }
    };
    let mut arguments_name = "__baml_arguments".to_string();
    while param_names.contains(&arguments_name.as_str()) {
        arguments_name.push('_');
    }
    let arguments = idents::ident(&arguments_name);
    let mut params = Vec::new();
    let mut converts = Vec::new();
    let mut argument_stmts = Vec::new();
    let mut callable_generic_decls: Vec<TokenStream> = Vec::new();
    let mut callable_index = 0usize;
    if matches!(receiver, Receiver::RefSelf) {
        argument_stmts.push(quote! { #arguments.receiver(self)?; });
    }
    for (arg, param_name) in host_arguments.iter().zip(&param_names) {
        let arg_name = arg.name.as_str();
        let param = idents::ident(param_name);
        if arg.default.is_none() && matches!(&arg.ty, baml_sdkgen_types::Ty::Function { .. }) {
            let CallableParts {
                args_tuple,
                ret,
                throws: cb_throws,
                host_params,
            } = translate_callable(&arg.ty, &gctx)
                .map_err(|u| skip(format!("callback `{arg_name}`: {}", u.reason)))?;
            let baml_sdkgen_types::Ty::Function {
                params: callback_params,
                ret: callback_ret,
                throws: callback_throws,
            } = &arg.ty
            else {
                unreachable!("matched a function type above");
            };
            let wire_ty::FunctionParts {
                params: wire_params,
                ret: wire_ret,
                throws: wire_throws,
            } = wire_ty::function_parts(
                callback_params,
                callback_ret,
                callback_throws,
                &gctx,
                &callback_type_var,
            )
            .map_err(|u| skip(format!("callback `{arg_name}`: {}", u.reason)))?;
            let cb_ident = format_ident!("__BamlCb{callable_index}");
            let marker_ident = format_ident!("__BamlCbMarker{callable_index}");
            callable_index += 1;
            callable_generic_decls.push(quote! {
                #cb_ident: ::baml_bridge::HostCallback<
                    #args_tuple, #ret, #marker_ident, Throws = #cb_throws
                >
            });
            callable_generic_decls.push(quote! { #marker_ident });
            params.push(quote! { #param: #cb_ident });
            argument_stmts.push(quote! {
                #arguments.callable(
                    #arg_name,
                    #param,
                    &[#(#host_params),*],
                    ::baml_bridge::host_value::CallableTy::new(
                        ::std::vec![#(#wire_params),*],
                        #wire_ret,
                        #wire_throws,
                    ),
                )?;
            });
            continue;
        }
        let ty = translate_ty::translate(&arg.ty, &gctx)
            .map_err(|u| skip(format!("argument `{arg_name}`: {}", u.reason)))?;
        let slot =
            declared(&arg.ty).map_err(|u| skip(format!("argument `{arg_name}`: {}", u.reason)))?;
        if arg.default.is_some() {
            params.push(quote! {
                #param: impl ::std::convert::Into<::baml_bridge::OptionalArg<#ty>>
            });
            converts.push(quote! {
                let #param = ::std::convert::Into::<::baml_bridge::OptionalArg<#ty>>::into(#param);
            });
            argument_stmts.push(quote! { #arguments.optional(#arg_name, &#param, &#slot)?; });
        } else {
            let mut value = quote! { &#param };
            if is_multi_arm_union(&arg.ty) {
                params.push(quote! { #param: impl ::std::convert::Into<#ty> });
                converts.push(quote! {
                    let #param: #ty = ::std::convert::Into::into(#param);
                });
            } else if let baml_sdkgen_types::Ty::Class(name, _) = &arg.ty
                && gctx.analysis.crossing(name) != Some(ClassCrossing::HostValue)
            {
                params.push(quote! { #param: impl ::std::borrow::Borrow<#ty> });
                value = quote! { ::std::borrow::Borrow::<#ty>::borrow(&#param) };
            } else {
                params.push(quote! { #param: #ty });
            }
            argument_stmts.push(quote! { #arguments.value(#arg_name, #value, &#slot)?; });
        }
    }

    let mut doc_attrs = doc_attrs(function.docstring.as_deref());
    match receiver {
        Receiver::RefSelf => {
            append_by_value_note(&mut doc_attrs, ByValueSubject::ReceiverAndArguments);
        }
        Receiver::None if !host_arguments.is_empty() => {
            append_by_value_note(&mut doc_attrs, ByValueSubject::Arguments);
        }
        Receiver::None => {}
    }
    append_errors_section(&mut doc_attrs, &raises_names(function.throws.as_ref()));

    let self_param = match receiver {
        Receiver::None => TokenStream::new(),
        Receiver::RefSelf => quote! { &self, },
    };
    let binding = |binding| idents::ident(names.binding(callable, binding));
    let sync_name = binding(Binding::Sync);
    let async_name = binding(Binding::Async);
    let sync_options_name = binding(Binding::SyncWithOptions);
    let async_options_name = binding(Binding::AsyncWithOptions);
    let mut control_name = "baml".to_string();
    while param_names.contains(&control_name.as_str()) {
        control_name.push('_');
    }
    let control = idents::ident(&control_name);
    let result_ty = quote! { ::std::result::Result<#ret, ::baml_bridge::Error<#throws>> };
    let arg_count = host_arguments.len()
        + usize::from(matches!(receiver, Receiver::RefSelf))
        + usize::from(fqn.ends_with("@stream"));
    let too_many_arguments_attr = if arg_count > 7 {
        quote! { #[allow(clippy::too_many_arguments)] }
    } else {
        TokenStream::new()
    };
    let schema_method_name_attr = if matches!(receiver, Receiver::RefSelf) {
        quote! { #[allow(clippy::should_implement_trait)] }
    } else {
        TokenStream::new()
    };

    let mut generic_decls: Vec<TokenStream> = own_params
        .iter()
        .chain(&effect_params)
        .map(|param| {
            let ident = idents::ident(param);
            quote! { #ident: ::baml_bridge::BamlValue }
        })
        .collect();
    generic_decls.extend(callable_generic_decls);
    let generics_decl = if generic_decls.is_empty() {
        TokenStream::new()
    } else {
        quote! { <#(#generic_decls),*> }
    };
    let type_args_expr = if type_args_scope.is_empty() {
        quote! { ::std::vec![] }
    } else {
        let entries = type_args_scope.iter().map(|param| {
            let ident = idents::ident(param);
            quote! {
                (
                    #param,
                    <#ident as ::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty(),
                )
            }
        });
        quote! { ::baml_bridge::encode::type_args(::std::vec![#(#entries),*]) }
    };

    let stream_with_bindings = if fqn.ends_with("@stream") {
        let with_name = binding(Binding::StreamWith);
        let with_async_name = binding(Binding::StreamWithAsync);
        quote! {
            #(#doc_attrs)*
            #too_many_arguments_attr
            #schema_method_name_attr
            pub fn #with_name #generics_decl (
                #self_param
                #(#params,)*
                options: ::baml_bridge::CallOptions,
            ) -> #result_ty {
                crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
                ::baml_bridge::runtime::invoke_sync(#fqn, |#arguments| {
                    #(#converts)*
                    #(#argument_stmts)*
                    options.append_to(#arguments)?;
                    ::std::result::Result::Ok(#type_args_expr)
                })
            }

            #(#doc_attrs)*
            #too_many_arguments_attr
            #schema_method_name_attr
            pub async fn #with_async_name #generics_decl (
                #self_param
                #(#params,)*
                options: ::baml_bridge::CallOptions,
            ) -> #result_ty {
                crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
                ::baml_bridge::runtime::invoke(#fqn, |#arguments| {
                    #(#converts)*
                    #(#argument_stmts)*
                    options.append_to(#arguments)?;
                    ::std::result::Result::Ok(#type_args_expr)
                })
                .await
            }
        }
    } else {
        TokenStream::new()
    };

    let controlled_bindings = quote! {
        #(#doc_attrs)*
        #[allow(clippy::too_many_arguments)]
        #schema_method_name_attr
        pub fn #sync_options_name #generics_decl (#self_param #(#params,)* #control: impl ::std::convert::Into<crate::BamlOptions>) -> #result_ty {
            crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
            let invocation_options: ::baml_bridge::invocation::InvocationOptions = ::std::convert::Into::<crate::BamlOptions>::into(#control).into();
            ::baml_bridge::runtime::invoke_sync_with_options(#fqn, |#arguments| {
                #(#converts)*
                #(#argument_stmts)*
                ::std::result::Result::Ok(#type_args_expr)
            }, invocation_options)
        }
        #(#doc_attrs)*
        #[allow(clippy::too_many_arguments)]
        #schema_method_name_attr
        pub async fn #async_options_name #generics_decl (#self_param #(#params,)* #control: impl ::std::convert::Into<crate::BamlOptions>) -> #result_ty {
            crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
            let invocation_options: ::baml_bridge::invocation::InvocationOptions = ::std::convert::Into::<crate::BamlOptions>::into(#control).into();
            ::baml_bridge::runtime::invoke_with_options(#fqn, |#arguments| {
                #(#converts)*
                #(#argument_stmts)*
                ::std::result::Result::Ok(#type_args_expr)
            }, invocation_options).await
        }
    };
    let sync_body = if fqn == "trace.current_context" {
        quote! { ::baml_bridge::invocation::current_context() }
    } else {
        quote! {
            ::baml_bridge::runtime::invoke_sync_with_options(#fqn, |#arguments| {
                #(#converts)*
                #(#argument_stmts)*
                ::std::result::Result::Ok(#type_args_expr)
            }, ::baml_bridge::invocation::InvocationOptions::default())
        }
    };
    let async_body = if fqn == "trace.current_context" {
        quote! { ::baml_bridge::invocation::current_context() }
    } else {
        quote! {
            ::baml_bridge::runtime::invoke_with_options(#fqn, |#arguments| {
                #(#converts)*
                #(#argument_stmts)*
                ::std::result::Result::Ok(#type_args_expr)
            }, ::baml_bridge::invocation::InvocationOptions::default()).await
        }
    };

    Ok(quote! {
        #(#doc_attrs)*
        #too_many_arguments_attr
        #schema_method_name_attr
        pub fn #sync_name #generics_decl (#self_param #(#params),*) -> #result_ty {
            crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
            #sync_body
        }

        #(#doc_attrs)*
        #too_many_arguments_attr
        #schema_method_name_attr
        pub async fn #async_name #generics_decl (#self_param #(#params),*) -> #result_ty {
            crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
            #async_body
        }

        #stream_with_bindings
        #controlled_bindings
    })
}

struct CallableParts {
    args_tuple: TokenStream,
    ret: TokenStream,
    throws: TokenStream,
    host_params: Vec<TokenStream>,
}

fn collect_effect_params(
    function: &Function,
    class_params: &[String],
    own_params: &[String],
) -> Vec<String> {
    let mut effect_params: Vec<String> = Vec::new();
    for arg in &function.arguments {
        if !arg.injected
            && arg.default.is_none()
            && let Some(baml_sdkgen_types::Ty::Function { throws, .. }) =
                crate::effect_rename::callback_root(&arg.ty)
            && let baml_sdkgen_types::Ty::TypeVar(name) = throws.as_ref()
        {
            let name = name.as_str();
            let already = class_params.iter().any(|p| p == name)
                || own_params.iter().any(|p| p == name)
                || effect_params.iter().any(|p| p == name);
            if !already {
                effect_params.push(name.to_string());
            }
        }
    }
    effect_params
}

fn translate_throws(
    ty: &baml_sdkgen_types::Ty,
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, translate_ty::Unsupported> {
    match ty {
        baml_sdkgen_types::Ty::Never => Ok(quote! { ::core::convert::Infallible }),
        _ => translate_ty::translate(ty, ctx),
    }
}

fn translate_callable(
    func: &baml_sdkgen_types::Ty,
    ctx: &TyCtx<'_>,
) -> Result<CallableParts, translate_ty::Unsupported> {
    let baml_sdkgen_types::Ty::Function {
        params,
        ret,
        throws,
        ..
    } = func
    else {
        unreachable!("translate_callable is only called on Ty::Function");
    };
    let mut arg_types = Vec::with_capacity(params.len());
    let mut host_params = Vec::with_capacity(params.len());
    for param in params {
        let inner = translate_ty::translate(&param.ty, ctx)?;
        let optional = matches!(
            param.mode,
            baml_sdkgen_types::CodegenFunctionParamMode::Optional
        );
        arg_types.push(if optional {
            quote! { ::std::option::Option<#inner> }
        } else {
            inner
        });
        let name = param.name.as_ref().map_or("", baml_base::Name::as_str);
        host_params.push(quote! {
            ::baml_bridge::HostParam { name: #name, optional: #optional }
        });
    }
    let args_tuple = match arg_types.as_slice() {
        [] => quote! { () },
        [one] => quote! { (#one,) },
        many => quote! { (#(#many),*) },
    };
    let ret_ty: &baml_sdkgen_types::Ty = ret;
    let ret = translate_ty::translate(ret_ty, ctx)?;
    let throws_ty: &baml_sdkgen_types::Ty = throws;
    let throws = translate_throws(throws_ty, ctx)?;
    Ok(CallableParts {
        args_tuple,
        ret,
        throws,
        host_params,
    })
}

fn is_multi_arm_union(ty: &baml_sdkgen_types::Ty) -> bool {
    match ty {
        baml_sdkgen_types::Ty::Union(items) => crate::unions::strip_null(items).0.len() >= 2,
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum ByValueSubject {
    Arguments,
    ReceiverAndArguments,
}

fn append_by_value_note(attrs: &mut Vec<TokenStream>, subject: ByValueSubject) {
    if !attrs.is_empty() {
        attrs.push(quote! { #[doc = ""] });
    }
    let lines: [&str; 3] = match subject {
        ByValueSubject::Arguments => [
            " Arguments are passed to the BAML runtime by value: mutations the",
            " BAML function body makes to its parameters stay runtime-side and",
            " are never written back to the caller's values.",
        ],
        ByValueSubject::ReceiverAndArguments => [
            " The receiver and any arguments are passed to the BAML runtime by",
            " value: mutations the BAML method body makes to `self` or its",
            " parameters stay runtime-side and are never written back.",
        ],
    };
    for line in lines {
        attrs.push(quote! { #[doc = #line] });
    }
}

fn raises_names(throws: Option<&baml_sdkgen_types::Ty>) -> Vec<String> {
    use baml_sdkgen_types::Ty;

    fn walk(ty: &Ty, out: &mut Vec<String>) {
        match ty {
            Ty::Class(name, _) | Ty::Enum(name) | Ty::TypeAlias(name) => {
                let n = name.name().to_string();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            Ty::Union(members) => members.iter().for_each(|m| walk(m, out)),
            _ => {}
        }
    }

    let mut out = Vec::new();
    if let Some(ty) = throws {
        walk(ty, &mut out);
    }
    out
}

fn append_errors_section(attrs: &mut Vec<TokenStream>, names: &[String]) {
    if names.is_empty() {
        return;
    }
    if !attrs.is_empty() {
        attrs.push(quote! { #[doc = ""] });
    }
    attrs.push(quote! { #[doc = " # Errors"] });
    attrs.push(quote! { #[doc = ""] });
    let listed = names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let line = format!(" Throws {listed}.");
    attrs.push(quote! { #[doc = #line] });
}

pub(crate) fn doc_attrs(docstring: Option<&str>) -> Vec<TokenStream> {
    let Some(doc) = docstring else {
        return Vec::new();
    };
    doc.lines()
        .map(|line| {
            let line = format!(" {}", line.trim_end());
            quote! { #[doc = #line] }
        })
        .collect()
}
