//! Class emission: a handle struct around the runtime's own instance, with the
//! class's methods.

use baml_sdkgen_types::{Class, Name};
use proc_macro2::TokenStream;

use super::function::{Receiver, emit_method};
use crate::{SkipWarning, analyze::ClassShape, translate_ty::TyCtx};

/// Emit the type + conversion impls for a class the analysis marked
/// emitted, shaped by its [`ClassShape`], plus an `impl` block with its
/// method bindings. Also returns non-fatal warnings: a method whose
/// signature is not representable skips individually — it never poisons
/// the class or its sibling methods (methods play no part in the analysis
/// fixpoint).
///
/// A field-translation failure here means the analysis and the
/// translator disagree on the supported subset — a generator bug; the
/// caller escalates rather than skipping.
pub(crate) fn emit(
    name: &Name,
    class: &Class,
    ctx: &TyCtx<'_>,
) -> Result<(TokenStream, Vec<SkipWarning>), SkipWarning> {
    let mut warnings = Vec::new();

    // The class's own `<...>` params come into scope for translating its
    // fields: a `Ty::TypeVar` naming one resolves to that Rust generic
    // parameter. `boxing_for` is inherited from `ctx` (set to this class).
    let class_params: Vec<String> = class
        .generic_params
        .iter()
        .map(|param| param.as_str().to_string())
        .collect();
    let field_ctx = TyCtx {
        generic_params: class_params.as_slice(),
        ..*ctx
    };

    // Field-site boxing does not apply to method signatures: a method
    // mentioning a same-SCC class (e.g. a static factory returning the
    // class itself) is not a containment edge, so its types translate
    // without a boxing owner. Scope (class params for instance methods,
    // plus each method's own) is threaded through `emit_method` instead.
    let method_ctx = TyCtx {
        analysis: ctx.analysis,
        unions: ctx.unions,
        leaf: ctx.leaf,
        fallback_leaves: &[],
        boxing_for: None,
        generic_params: &[],
    };
    let mut method_tokens: Vec<TokenStream> = Vec::new();
    // Statics bind only their own `<...>` params — no receiver exists, so
    // no class TypeVars ride the call ("no phantom class params"); the
    // Rust caller names the impl's class params (turbofish on the struct),
    // but those bindings are namespace-only and never sent. Instance
    // methods bind the class params (from the monomorphized receiver)
    // ahead of their own.
    for (methods, receiver, method_class_params) in [
        (&class.static_methods, Receiver::None, &[] as &[String]),
        (
            &class.instance_methods,
            Receiver::RefHandle,
            class_params.as_slice(),
        ),
    ] {
        for method in methods {
            match emit_method(name, method, receiver, method_class_params, &method_ctx) {
                Ok(tokens) => method_tokens.push(tokens),
                Err(warning) => warnings.push(warning),
            }
        }
    }

    // A class the library treats as opaque (an opaque class) is a handle;
    // every `ClassShape::Fields` class emits a single handle struct
    // `pub struct Foo(ObjectHandle)` directly.
    if crate::native::native_opaque(name, ctx.analysis) {
        let tokens = crate::native::opaque_class(
            name,
            class.docstring.as_deref(),
            &method_tokens,
            ctx.analysis,
        );
        return Ok((tokens, warnings));
    }
    let tokens = match ClassShape::of(class) {
        ClassShape::Fields(properties) => crate::bridge3::emit_class_handle(
            name,
            class,
            properties,
            &field_ctx,
            &class_params,
            &method_tokens,
        )?,
        ClassShape::Opaque => unreachable!("`{name}` is opaque and handled above"),
        ClassShape::Bridged | ClassShape::Media => {
            unreachable!("the analysis emits no class with a crossing of its own: `{name}`")
        }
    };
    Ok((tokens, warnings))
}
