//! Callable emission — free functions and class methods: one async binding
//! (the plain name) and one blocking `_sync` binding per BAML callable, both
//! thin wrappers over `baml_bridge::runtime`.

use baml_sdkgen_types::{ClassCrossing, Function, Name};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{
    SkipWarning, idents,
    names::{Binding, CallableId},
    translate_ty::{self, TyCtx},
};

/// How a binding receives its subject: free functions and static methods
/// have no receiver; instance methods take `&self` and send it as the
/// `"self"` kwarg — the engine-side method's real first parameter, which
/// the pool builder strips from [`Function::arguments`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receiver {
    None,
    /// Instance method on a Bridge3 `<Class>Ref` handle (`&self` sends `ARG_HANDLE`).
    RefHandle,
}

/// Emit the sync + async bindings for a free function, or a skip warning
/// when any type in its signature (arguments, return, throws contract)
/// is not yet representable.
pub(crate) fn emit(
    name: &Name,
    function: &Function,
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    let fqn = name.to_string();
    if name.name().as_str().contains('$') {
        return Err(SkipWarning::new(
            name,
            "`$` functions are compiler-generated and not emitted",
        ));
    }
    // Generic free functions ARE emitted: their `<...>` params become Rust
    // generics bound by `BamlValue`. TypeVars that appear in positions the
    // translator can't represent still make the whole function skip, at the
    // per-type translation site.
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

/// Emit the sync + async bindings for a static or instance method, shaped
/// for the enclosing class's `impl` block. The wire FQN is
/// `<class fqn>.<method name>` — the engine resolves it like any other
/// function, so the binding body is the free-function one plus (for
/// instance methods) the receiver kwarg and the class `TypeVar` bindings.
///
/// `class_params` are the enclosing class's `<...>` params — pass them for
/// instance methods only. A static has no receiver, so no class `TypeVar`s
/// bind through it: its frame has only the method's own params ("no
/// phantom class params"), and a class param in its signature would have
/// no binding to ride on — passing `&[]` keeps that fail-closed (such a
/// signature fails translation instead of silently not binding).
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
            "`$` methods are compiler-generated and not emitted",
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

/// Shared body of [`emit`] / [`emit_method`]: translate the signature and
/// build the sync + async wrapper pair.
fn emit_binding(
    fqn: &str,
    local: bool,
    callable: &CallableId,
    function: &Function,
    receiver: Receiver,
    class_params: &[String],
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    crate::projections::with_signature(function, ctx.analysis.pool(), || {
        emit_binding_in(fqn, local, callable, function, receiver, class_params, ctx)
    })
}

fn emit_binding_in(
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

    if let Some(reason) = crate::native::function_skip(
        function,
        local,
        matches!(callable, CallableId::Method { .. }),
        !class_params.is_empty(),
        ctx.analysis,
    ) {
        return Err(skip(reason));
    }

    // The class's params (for instance methods) and the callee's own
    // `<...>` params come into scope for translating this binding's
    // signature: a `Ty::TypeVar` naming either resolves to that Rust
    // generic parameter (the class's come from the `impl` header, the
    // callee's own from this binding's `<...>`).
    let own_params: Vec<String> = function
        .generic_params
        .iter()
        .map(|param| param.as_str().to_string())
        .collect();
    if own_params.iter().any(|own| class_params.contains(own)) {
        return Err(skip(
            "method type parameter shadows enclosing class type parameter".to_string(),
        ));
    }
    // A callback parameter with an inferred `throws` carries a synthetic
    // effect-param typevar (the type system desugars `foo(cb: () -> void)` to
    // `foo<E>(cb: () -> void throws E) -> … throws E`). It is deliberately NOT
    // in `generic_params` — kept off the language-agnostic surface so erasing
    // SDKs are unaffected — but the Rust binding realizes it as an explicit
    // generic tied to the callback's associated `Throws`, so the inferred
    // outer `throws` (which references it) resolves.
    let effect_params = collect_effect_params(function, class_params, &own_params);
    // Translation scope: class params, the callee's own params, then the
    // effect params — a `Ty::TypeVar` naming any of them resolves.
    let translation_scope: Vec<String> = class_params
        .iter()
        .chain(&own_params)
        .chain(&effect_params)
        .cloned()
        .collect();
    let gctx = TyCtx {
        generic_params: translation_scope.as_slice(),
        ..*ctx
    };
    let names = &ctx.analysis.names;
    let param_names: Vec<&str> = function
        .arguments
        .iter()
        .map(|argument| names.param(callable, &argument.name))
        .collect();

    let is_hidden_iface_method = matches!(
        callable,
        CallableId::Method { class, method }
            if ctx.analysis.hidden_methods.contains(&(class.clone(), method.to_string()))
    );
    let bridge3_ref_mode =
        own_params.is_empty() && class_params.is_empty() && !is_hidden_iface_method;

    let ret = match &function.return_type {
        baml_sdkgen_types::Ty::Never => quote! { ::core::convert::Infallible },
        other => crate::bridge3::ref_ty(other, &gctx)
            .map_err(|u| skip(format!("return: {}", u.reason)))?,
    };
    let throws = match &function.throws {
        None => quote! { ::core::convert::Infallible },
        Some(ty) => crate::bridge3::ref_throws_ty(ty, &gctx)
            .map_err(|u| skip(format!("throws contract: {}", u.reason)))?,
    };

    let mut params = Vec::new();
    let mut converts = Vec::new();
    let mut native_params: Vec<crate::native::Param<'_>> = Vec::new();
    let mut ref_params: Vec<crate::native::RefParam<'_>> = Vec::new();
    // Callable parameters contribute two generic parameters each — the
    // closure type and its `HostCallback` marker — merged into the binding's
    // generics, and are registered as host closures rather than sent by value.
    let mut callable_generic_decls: Vec<TokenStream> = Vec::new();
    // The generics in this binding's scope, which a callback's generics
    // are named apart from.
    let mut native_generic_names: Vec<String> = translation_scope.clone();
    for (arg, param_name) in function.arguments.iter().zip(&param_names) {
        let arg_name = arg.name.as_str();
        let param = idents::ident(param_name);
        // A direct callable parameter (`(…) -> R`) is registered as a host
        // closure rather than sent as a value: the binding takes it as a
        // generic bound by `HostCallback`, registers it with the arguments builder,
        // and sends the resulting handle on the wire. Only a *direct*,
        // non-defaulted callable is handled here; one nested in a
        // union/optional or behind a default falls through to `translate_ty`
        // and skips (fail closed) — "callables only in direct parameter
        // position".
        if arg.default.is_none() && matches!(&arg.ty, baml_sdkgen_types::Ty::Function { .. }) {
            let CallableParts {
                args_tuple,
                ret,
                throws: cb_throws,
            } = translate_callable(&arg.ty, &gctx)
                .map_err(|u| skip(format!("callback `{arg_name}`: {}", u.reason)))?;
            // The closure is registered as a host function when the
            // arguments are written (kind 1 and its id). Its two
            // generics are named after the parameter, as its effect
            // parameter is (`f` → `FFn`, `FFnMarker`, `FError`), apart
            // from every generic already in scope.
            let base = idents::pascal_case(arg_name);
            let mut fn_name = format!("{base}Fn");
            while native_generic_names.contains(&fn_name)
                || native_generic_names.contains(&format!("{fn_name}Marker"))
            {
                fn_name.push('_');
            }
            let marker_name = format!("{fn_name}Marker");
            native_generic_names.push(fn_name.clone());
            native_generic_names.push(marker_name.clone());
            let cb_ident = format_ident!("{fn_name}");
            let marker_ident = format_ident!("{marker_name}");
            callable_generic_decls.push(quote! {
                #cb_ident: crate::baml_bridge::HostCallback<
                    #args_tuple, #ret, #marker_ident, Throws = #cb_throws
                >
            });
            callable_generic_decls.push(quote! { #marker_ident });
            params.push(quote! { #param: #cb_ident });
            native_params.push(crate::native::Param {
                ident: param.clone(),
                baml_name: arg_name,
                ty: &arg.ty,
                has_default: false,
                value: quote! { #param },
            });
            ref_params.push(crate::native::RefParam {
                baml_name: arg_name,
                ty: &arg.ty,
                has_default: false,
                encode_arg: quote! { __w.host_fn(#param); },
            });
            continue;
        }
        if bridge3_ref_mode && arg.default.is_none() {
            // Rebind parameters named `__w` / `__r` so they never collide with
            // the closure's writer/reader parameters in `function_bodies_ref`.
            let safe_param = if *param_name == "__w" || *param_name == "__r" {
                let rebound = format_ident!("__baml_arg_{param_name}");
                converts.push(quote! { let #rebound = #param; });
                rebound
            } else {
                param.clone()
            };
            let mp = crate::bridge3::native_param(&safe_param, &arg.ty, &gctx)
                .map_err(|u| skip(format!("argument `{arg_name}`: {}", u.reason)))?;
            let decl = if safe_param != param {
                // Keep the original public parameter name in the signature.
                let ty_tokens = mp.decl.to_string();
                let after_colon = ty_tokens
                    .split_once(':')
                    .map(|(_, rhs)| rhs)
                    .unwrap_or("()");
                let rhs: TokenStream = after_colon.parse().unwrap_or_default();
                quote! { #param: #rhs }
            } else {
                mp.decl
            };
            params.push(decl);
            if !mp.convert.is_empty() {
                converts.push(mp.convert);
            }
            ref_params.push(crate::native::RefParam {
                baml_name: arg_name,
                ty: &arg.ty,
                has_default: false,
                encode_arg: mp.encode_slot,
            });
            continue;
        }
        let ty = crate::bridge3::ref_ty(&arg.ty, &gctx)
            .map_err(|u| skip(format!("argument `{arg_name}`: {}", u.reason)))?;
        let native_value = if is_multi_arm_union(&arg.ty) || arg.default.is_some() {
            quote! { &#param }
        } else if let baml_sdkgen_types::Ty::Class(name, _) = &arg.ty
            && gctx.analysis.crossing(name) != Some(ClassCrossing::HostValue)
        {
            quote! { ::std::borrow::Borrow::<#ty>::borrow(&#param) }
        } else {
            quote! { &#param }
        };
        native_params.push(crate::native::Param {
            ident: param.clone(),
            baml_name: arg_name,
            ty: &arg.ty,
            has_default: arg.default.is_some(),
            value: native_value,
        });
        if bridge3_ref_mode {
            let inner = crate::native::encode_value(&arg.ty, &quote! { __set }, &gctx);
            ref_params.push(crate::native::RefParam {
                baml_name: arg_name,
                ty: &arg.ty,
                has_default: true,
                encode_arg: quote! {
                    match &#param {
                        crate::baml_bridge::OptionalArg::Unset => __w.slot_omitted(),
                        crate::baml_bridge::OptionalArg::Set(__set) => { #inner }
                    }
                },
            });
        }
        if arg.default.is_some() {
            // A defaulted BAML parameter: the wrapper accepts anything
            // convertible into `OptionalArg` so call sites pass a plain
            // value, `None` for explicit null, or `Unset` to let the
            // engine evaluate the default.
            params.push(quote! {
                #param: impl ::std::convert::Into<crate::baml_bridge::OptionalArg<#ty>>
            });
            converts.push(quote! {
                let #param = ::std::convert::Into::<crate::baml_bridge::OptionalArg<#ty>>::into(#param);
            });
        } else {
            // Union-typed parameters accept anything convertible into the
            // synthesized enum, so call sites pass bare arm values
            // through the per-arm `From` impls.
            if is_multi_arm_union(&arg.ty) {
                params.push(quote! { #param: impl ::std::convert::Into<#ty> });
                converts.push(quote! {
                    let #param: #ty = ::std::convert::Into::into(#param);
                });
            } else if let baml_sdkgen_types::Ty::Class(name, _) = &arg.ty
                && gctx.analysis.crossing(name) != Some(ClassCrossing::HostValue)
            {
                // Encoding only reads the argument, so class-typed
                // parameters accept `value` or `&value` (or an `Arc`/`Box`
                // of it): a caller reusing one value across calls does not
                // clone it per call. A host's own value is a shared handle
                // (`baml_bridge::HostValue`), taken by value.
                params.push(quote! { #param: impl ::std::borrow::Borrow<#ty> });
            } else {
                params.push(quote! { #param: #ty });
            }
        }
    }

    let mut doc_attrs = doc_attrs(function.docstring.as_deref());
    // The binding an interface trait's impl calls: not part of the class's
    // own surface.
    if let CallableId::Method { class, method } = callable
        && ctx
            .analysis
            .hidden_methods
            .contains(&(class.clone(), method.to_string()))
    {
        doc_attrs.push(quote! { #[doc(hidden)] });
    }
    // The `# Errors` section goes LAST: rustdoc folds everything after a
    // heading into that section, so the prose notes must precede it.
    append_errors_section(&mut doc_attrs, &raises_names(function.throws.as_ref()));

    let self_param = match receiver {
        Receiver::None => TokenStream::new(),
        Receiver::RefHandle => quote! { &self, },
    };
    let binding = |binding| idents::ident(names.binding(callable, binding));
    let fn_name = binding(Binding::Direct);
    let options_name = binding(Binding::DirectWithOptions);
    let is_async = ctx.analysis.client_mode == crate::ClientMode::Async;
    let async_kw = if is_async {
        quote! { async }
    } else {
        TokenStream::new()
    };
    let mut control_name = "baml".to_string();
    while param_names.contains(&control_name.as_str()) {
        control_name.push('_');
    }
    let control = idents::ident(&control_name);
    let result_ty = quote! { ::std::result::Result<#ret, crate::baml_bridge::Error<#throws>> };
    // The receiver counts toward clippy's tally (`self` is one of the
    // `fn_decl` inputs), so it counts here too.
    let arg_count = function.arguments.len() + usize::from(matches!(receiver, Receiver::RefHandle));
    let too_many_arguments_attr = if arg_count > 7 {
        quote! { #[allow(clippy::too_many_arguments)] }
    } else {
        TokenStream::new()
    };
    // BAML callable names are part of the user's schema and cannot be
    // renamed merely because one matches a conventional Rust trait method
    // such as `clone`. The generated binding intentionally remains an
    // inherent method.
    let schema_method_name_attr = if matches!(receiver, Receiver::RefHandle) {
        quote! { #[allow(clippy::should_implement_trait)] }
    } else {
        TokenStream::new()
    };

    // Each TypeVar becomes a Rust generic bound by `BamlValue` (the only
    // bound the SDK can express — interfaces/traits aren't wired up), and
    // its concrete binding is sent explicitly in `type_args`. Rust call
    // sites are always fully monomorphic, so we never lean on the engine's
    // argument-side inference: every param is bound by name here. Only the
    // callee's OWN params are declared on this binding — an instance
    // method's class params are declared by the enclosing `impl` header —
    // but the wire bindings cover the whole scope, class params first
    // (the De Bruijn order the engine expects).
    // User generics and synthetic effect params are both emitted as
    // `<T: BamlValue>`: the effect param is inferred from its callback's
    // `Throws`, but it is a first-class generic in the Rust signature.
    // On the native back end an effect param only needs to be read back
    // from a thrown value (`BamlThrows`); a type parameter is instantiated
    // with its Rust type and carries both forms (`BamlValue`).
    // A parameter a projection reads (`T.Item`) also implements the
    // interface's trait: `T: BamlValue + Source`.
    let projection_bounds = crate::projections::bounds(function);
    let mut generic_decls: Vec<TokenStream> = Vec::new();
    generic_decls.extend(
        own_params
            .iter()
            .map(|param| {
                let ident = idents::ident(param);
                let traits = projection_bounds
                    .get(param)
                    .into_iter()
                    .flatten()
                    .filter(|interface| ctx.analysis.is_emitted(interface))
                    .map(|interface| crate::translate_ty::type_path(interface, ctx.analysis));
                quote! { #ident: crate::baml_bridge::BamlValue #(+ #traits)* }
            })
            .chain(effect_params.iter().map(|param| {
                let ident = idents::ident(param);
                quote! { #ident: crate::baml_bridge::BamlThrows }
            })),
    );
    generic_decls.extend(callable_generic_decls);
    let generics_decl = if generic_decls.is_empty() {
        TokenStream::new()
    } else {
        quote! { <#(#generic_decls),*> }
    };
    let library_fqn = match callable {
        CallableId::Function(name) => crate::native::library_name(name),
        CallableId::Method { class, method } => ctx
            .analysis
            .impl_library_names
            .get(&(class.clone(), method.to_string()))
            .cloned()
            .unwrap_or_else(|| {
                format!("{}.{}", crate::native::library_name(class), method.as_str())
            }),
    };
    let crate::native::Bodies { call, call_with } = if bridge3_ref_mode {
        let receiver_ref = match receiver {
            Receiver::None => None,
            Receiver::RefHandle => match callable {
                CallableId::Method { class, .. } => Some((class, quote! { self })),
                CallableId::Function(_) => None,
            },
        };
        crate::native::function_bodies_ref(
            &library_fqn,
            receiver_ref.as_ref(),
            &ref_params,
            &function.return_type,
            function.throws.as_ref(),
            &converts,
            &control,
            local,
            &gctx,
        )
    } else {
        let receiver_value = match receiver {
            Receiver::None => None,
            Receiver::RefHandle => match callable {
                CallableId::Method { class, .. } => Some((class, quote! { self })),
                CallableId::Function(_) => None,
            },
        };
        // The library numbers a method's type parameters class first, for
        // static methods too (the `impl` header has them in scope).
        let native_type_params: Vec<String> = match callable {
            CallableId::Method { class, .. } => ctx
                .analysis
                .native
                .class_params(class)
                .iter()
                .chain(&own_params)
                .cloned()
                .collect(),
            CallableId::Function(_) => own_params,
        };
        crate::native::function_bodies(
            &library_fqn,
            receiver_value.as_ref(),
            &native_params,
            &function.return_type,
            function.throws.as_ref(),
            &converts,
            &control,
            &native_type_params,
            local,
            &gctx,
        )
    };
    Ok(quote! {
        #(#doc_attrs)*
        #too_many_arguments_attr
        #schema_method_name_attr
        pub #async_kw fn #fn_name #generics_decl (#self_param #(#params),*) -> #result_ty {
            #call
        }

        #(#doc_attrs)*
        #[allow(clippy::too_many_arguments)]
        #schema_method_name_attr
        pub #async_kw fn #options_name #generics_decl (#self_param #(#params,)* #control: impl ::std::convert::Into<crate::BamlOptions>) -> #result_ty {
            #call_with
        }
    })
}

/// The Rust pieces a `(…) -> R` callable parameter contributes to the
/// [`HostCallback`] bound (`crate::baml_bridge::HostCallback`).
struct CallableParts {
    /// `(A1, A2, …)` — the closure's argument tuple (`(A,)` for one arg,
    /// `()` for none).
    args_tuple: TokenStream,
    /// The closure's return type.
    ret: TokenStream,
    /// The closure's error type, for the `HostCallback::Throws` binding
    /// (`Infallible` for a `never`-throwing callable).
    throws: TokenStream,
}

/// Collect the synthetic effect-param typevars a function's direct callback
/// parameters carry in their inferred `throws` (the implicit `throws E`
/// generics), in declaration order and deduped. A callback whose `throws`
/// names a class or a *user* generic is already declared, so those are
/// excluded — only the synthetic ones (absent from `generic_params`) surface
/// here.
fn collect_effect_params(
    function: &Function,
    class_params: &[String],
    own_params: &[String],
) -> Vec<String> {
    let mut effect_params: Vec<String> = Vec::new();
    for arg in &function.arguments {
        if arg.default.is_none()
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

/// Translate a `Ty::Function` in direct parameter position into the pieces a
/// host-callable binding needs. The callable's declared `throws` does not
/// appear: the `HostCallback` bound leaves the closure's error type free (a
/// marker disambiguates infallible / typed-throw / opaque-throw closures), so
/// any error family is accepted and the BAML-declared contract governs only
/// the wire at runtime.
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
    for param in params {
        let inner = crate::bridge3::ref_ty(&param.ty, ctx)?;
        // An optional callable parameter is delivered to the closure as
        // `Option<T>` — a BAML-omitted optional arrives as `None`, matching
        // the dispatcher's null-fill; a required one as `T`.
        let optional = matches!(
            param.mode,
            baml_sdkgen_types::CodegenFunctionParamMode::Optional
        );
        arg_types.push(if optional {
            quote! { ::std::option::Option<#inner> }
        } else {
            inner
        });
    }
    // A one-element tuple needs its trailing comma; the parenthesized form
    // `(A)` is just `A`, not `(A,)`.
    let args_tuple = match arg_types.as_slice() {
        [] => quote! { () },
        [one] => quote! { (#one,) },
        many => quote! { (#(#many),*) },
    };
    let ret = crate::bridge3::ref_ty(ret, ctx)?;
    let throws = match throws.as_ref() {
        baml_sdkgen_types::Ty::Never => quote! { ::core::convert::Infallible },
        throws => crate::bridge3::ref_ty(throws, ctx)?,
    };
    Ok(CallableParts {
        args_tuple,
        ret,
        throws,
    })
}

/// Whether a parameter type is a multi-arm union after null-stripping —
/// i.e. its translation is (an `Option` of) a synthesized union enum,
/// which parameters accept via `impl Into<_>`.
fn is_multi_arm_union(ty: &baml_sdkgen_types::Ty) -> bool {
    match ty {
        baml_sdkgen_types::Ty::Union(items) => crate::unions::strip_null(items).0.len() >= 2,
        _ => false,
    }
}

/// Collect the unqualified leaf names of the thrown types in a `throws`
/// `Ty`, in source order, de-duping exact-equal names. Class/Enum/TypeAlias
/// contribute their unqualified leaf name; a union contributes each
/// member's; anything else (primitives) contributes nothing. Mirrors the
/// python emitter's `collect_raises_names` so both SDKs document the same
/// name set.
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

/// Append the `# Errors` rustdoc section naming the BAML `throws`
/// contract's types — the section `clippy::missing_errors_doc` asks for,
/// and the Rust rendering of the same names python puts in a Google-style
/// `Raises:` docstring block. No-op when the contract names no nominal
/// types (including `throws: None`).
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

/// BAML docstring → `#[doc = "…"]` attributes (rendered as `///` by the
/// pretty-printer), one per line.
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
