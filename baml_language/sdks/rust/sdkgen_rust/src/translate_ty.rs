//! `baml_sdkgen_types::Ty` → Rust type expression.
//!
//! Emitted types are fully qualified (`::std::string::String`, never bare
//! `String`; nominal types as absolute `crate::…` paths) so user-declared
//! BAML symbols can never shadow them under `PreserveCase`.
//!
//! Types the Rust SDK cannot represent yet return [`Unsupported`]; the
//! caller skips the enclosing symbol and reports it — never erasing to a
//! catch-all type.

use baml_base::qualified_name::BAML_JSON_JSON;
use baml_sdkgen_types::{ClassCrossing, CodegenFunctionParamMode, Name, Ty};
use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    analyze::Analysis,
    idents,
    unions::{self, UnionRegistry},
};

/// A type the generator cannot translate yet. The reason names the
/// missing capability for the skip warning.
#[derive(Debug)]
pub(crate) struct Unsupported {
    pub(crate) reason: String,
}

pub(crate) const MAX_BRIDGE_TUPLE_ARITY: usize = 32;

pub(crate) fn tuple_arity_is_supported(arity: usize) -> bool {
    (1..=MAX_BRIDGE_TUPLE_ARITY).contains(&arity)
}

pub(crate) fn unsupported_tuple_arity(arity: usize) -> Option<String> {
    (!tuple_arity_is_supported(arity)).then(|| {
        if arity == 0 {
            "unsupported type: empty tuple".to_string()
        } else {
            format!(
                "unsupported type: tuple of {arity} slots (the Rust SDK converts tuples of at most \
                 {MAX_BRIDGE_TUPLE_ARITY})"
            )
        }
    })
}

fn unsupported(what: &str) -> Unsupported {
    Unsupported {
        reason: format!("unsupported type: {what}"),
    }
}

/// Context for one type translation.
pub(crate) struct TyCtx<'a> {
    pub(crate) analysis: &'a Analysis,
    /// Synthesized union enums, and the (renamed) leaf the translated
    /// symbol lives in — union references resolve to that leaf's enums.
    pub(crate) unions: &'a UnionRegistry,
    pub(crate) leaf: &'a [String],
    /// Secondary leaves searched for synthesized union enums when `leaf` has no
    /// entry (used by interface trait signatures whose union enum was
    /// registered in an implementing class's leaf).
    pub(crate) fallback_leaves: &'a [Vec<String>],
    /// Set when translating the fields of a class: that class's name.
    /// References to classes in the same containment SCC are boxed at
    /// the field site (outside heap-indirected containers) so recursive
    /// classes stay finite-sized.
    pub(crate) boxing_for: Option<&'a Name>,
    /// `TypeVar` names in scope — the enclosing generic function's own
    /// `<...>` params, in declaration order. A `Ty::TypeVar` naming one of
    /// these translates to that Rust generic parameter; a `TypeVar` not in
    /// scope is unsupported (fail closed). Empty everywhere except inside a
    /// generic function's signature (class fields, non-generic functions,
    /// and — for now — methods have no `TypeVar`s in scope).
    pub(crate) generic_params: &'a [String],
}

/// Translate a resolved BAML type to its Rust type expression.
pub(crate) fn translate(ty: &Ty, ctx: &TyCtx<'_>) -> Result<TokenStream, Unsupported> {
    translate_inner(ty, ctx, false)
}

/// Translate a function's declared throws contract.
///
/// Open BAML interfaces cannot be represented as Rust values. When one is
/// present in a throws contract, leave it to `Error::Runtime` (which preserves
/// its class name, message, and trace) while retaining the typed Rust surface
/// for every representable concrete arm.
pub(crate) fn translate_throws(ty: &Ty, ctx: &TyCtx<'_>) -> Result<TokenStream, Unsupported> {
    let Some(filtered) = unions::filter_throws_type(ty, ctx.analysis) else {
        return Ok(quote! { ::core::convert::Infallible });
    };
    translate(&filtered, ctx)
}

/// Whether `name` is the stdlib's recursive `baml.json.json` alias. A
/// recursive alias cannot be a plain Rust `type`, so this one alias is
/// special-cased: it translates to `baml_bridge::Json` (`serde_json::Value`)
/// wherever it is referenced, whether or not its alias item is in the pool.
/// Matched by its exact compiler-owned FQN, never by the shape of its
/// expansion, so a look-alike user alias keeps the ordinary recursive-alias
/// treatment.
pub(crate) fn is_canonical_json(name: &Name) -> bool {
    name == &Name::from_dotted_path(BAML_JSON_JSON)
}

/// The absolute `crate::…` path of an emitted nominal type.
pub(crate) fn type_path(name: &Name, analysis: &Analysis) -> TokenStream {
    let mods = analysis
        .names
        .module_path(name)
        .iter()
        .map(|seg| idents::ident(seg));
    let type_ident = idents::ident(analysis.names.type_name(name));
    quote! { crate::#(#mods::)*#type_ident }
}

fn translate_inner(ty: &Ty, ctx: &TyCtx<'_>, under_heap: bool) -> Result<TokenStream, Unsupported> {
    match ty {
        Ty::Int => Ok(quote! { ::core::primitive::i64 }),
        Ty::Bigint => Ok(quote! { crate::baml_bridge::BigInt }),
        Ty::Float => Ok(quote! { ::core::primitive::f64 }),
        Ty::String => Ok(quote! { ::std::string::String }),
        Ty::Bool => Ok(quote! { ::core::primitive::bool }),
        // BAML's unit type (`null`, also spelled `void`) surfaces as Rust's:
        // null rides the wire as an absent value.
        Ty::Null => Ok(quote! { () }),
        // Rust cannot refine value-level literals in types; a literal type
        // widens to its base primitive (the same widening TS applies going
        // from `Literal[42]`-style types to `number`).
        Ty::Literal(lit, ..) => Ok(match lit {
            baml_base::Literal::Int(_) => quote! { ::core::primitive::i64 },
            baml_base::Literal::Bigint(_) => quote! { crate::baml_bridge::BigInt },
            baml_base::Literal::Float(_) => quote! { ::core::primitive::f64 },
            baml_base::Literal::String(_) => quote! { ::std::string::String },
            baml_base::Literal::Bool(_) => quote! { ::core::primitive::bool },
        }),
        Ty::Uint8Array => Ok(quote! { ::std::vec::Vec<::core::primitive::u8> }),
        Ty::List(inner) => {
            let inner = translate_inner(inner, ctx, true)?;
            Ok(quote! { ::std::vec::Vec<#inner> })
        }
        Ty::Tuple(items) => {
            if let Some(reason) = unsupported_tuple_arity(items.len()) {
                return Err(Unsupported { reason });
            }
            let translated = items
                .iter()
                .map(|item| translate_inner(item, ctx, under_heap))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(quote! { (#(#translated,)*) })
        }
        Ty::Map { key, value, .. } => {
            // The language restricts map keys to strings (E0067); the
            // codegen-facing Ty is more permissive, so fail closed on
            // anything else rather than guessing a wire stringification.
            match key.as_ref() {
                Ty::String => {}
                other => return Err(unsupported(&format!("map key type ({other})"))),
            }
            let value = translate_inner(value, ctx, true)?;
            Ok(quote! { crate::baml_bridge::Map<::std::string::String, #value> })
        }
        Ty::Union(items) => {
            // A union is its flat members (aliases and nested unions
            // spliced): `null` among them is optionality, `Option` of the
            // rest. One remaining member is that member; several are the
            // module's enum for the union.
            let (written, written_null) = unions::strip_null(items);
            let (arms, had_null) = match ctx.unions.flat(items) {
                // One arm besides `null` (`Part?`) keeps its own spelling,
                // an alias's name included.
                Some(flat) if written.len() == 1 => (written, flat.nullable),
                Some(flat) => (flat.members.clone(), flat.nullable),
                None => (written, written_null),
            };
            let inner = match arms.as_slice() {
                [] => quote! { () },
                [only] => translate_inner(only, ctx, under_heap)?,
                arms => {
                    let mut fallback_ambiguous = false;
                    let resolved = if let Some(u) = ctx.unions.lookup(ctx.leaf, items) {
                        Some((ctx.leaf, u))
                    } else {
                        let mut matches = ctx.fallback_leaves.iter().filter_map(|leaf| {
                            ctx.unions.lookup(leaf, items).map(|u| (leaf.as_slice(), u))
                        });
                        match (matches.next(), matches.next()) {
                            (Some(only), None) => Some(only),
                            (Some(_), Some(_)) => {
                                fallback_ambiguous = true;
                                None
                            }
                            (None, _) => None,
                        }
                    };
                    let Some((union_leaf, union_enum)) = resolved else {
                        if fallback_ambiguous {
                            return Err(Unsupported {
                                reason: format!(
                                    "interface method union has distinct synthesized enums in multiple implementor modules: {}",
                                    arms.iter()
                                        .map(std::string::ToString::to_string)
                                        .collect::<Vec<_>>()
                                        .join(" | ")
                                ),
                            });
                        }
                        let unrepresentable = arms.iter().find(|arm| {
                            !matches!(arm, Ty::Literal(..))
                                && !unions::arm_is_representable(arm, ctx.analysis)
                        });
                        return Err(Unsupported {
                            reason: unions::shape_error(arms)
                                .or_else(|| {
                                    unrepresentable
                                        .map(|arm| format!("unsupported union member: {arm}"))
                                })
                                .unwrap_or_else(|| {
                                    format!(
                                        "union references a skipped or unknown type: {}",
                                        arms.iter()
                                            .map(std::string::ToString::to_string)
                                            .collect::<Vec<_>>()
                                            .join(" | ")
                                    )
                                }),
                        });
                    };
                    let enum_ident = idents::ident(&union_enum.rust_name);
                    let mods: Vec<_> = union_leaf.iter().map(|seg| idents::ident(seg)).collect();
                    // A generic union enum (a `TypeVar` arm) is referenced
                    // with its type parameters supplied — each must be a
                    // generic param in scope at this site, else fail closed.
                    let generics = if union_enum.generic_params.is_empty() {
                        TokenStream::new()
                    } else {
                        let mut args = Vec::new();
                        for param in &union_enum.generic_params {
                            if !ctx.generic_params.iter().any(|scoped| scoped == param) {
                                return Err(Unsupported {
                                    reason: format!(
                                        "union references type variable `{param}` not in scope"
                                    ),
                                });
                            }
                            args.push(idents::ident(param));
                        }
                        quote! { <#(#args),*> }
                    };
                    let path = quote! { crate::#(#mods::)*#enum_ident #generics };
                    // The enum holds class arms by value, so a same-SCC
                    // class arm makes the enum itself part of the
                    // containment cycle — box the enum reference.
                    let boxed = !under_heap
                        && ctx.boxing_for.is_some_and(|owner| {
                            arms.iter()
                                .any(|arm| arm_holds_inline(arm, owner, ctx.analysis))
                        });
                    if boxed {
                        quote! { ::std::boxed::Box<#path> }
                    } else {
                        path
                    }
                }
            };
            if had_null {
                Ok(quote! { ::std::option::Option<#inner> })
            } else {
                Ok(inner)
            }
        }
        Ty::Class(name, args) => {
            // A class with a crossing of its own is the `baml_bridge` type
            // for that crossing.
            match (ctx.analysis.crossing(name), &args[..]) {
                (Some(ClassCrossing::FunctionSpec), [output]) => {
                    let output = translate_inner(output, ctx, true)?;
                    return Ok(quote! { crate::baml_bridge::FunctionSpec<#output> });
                }
                (Some(ClassCrossing::Stream), [value]) => {
                    let value = translate_inner(value, ctx, true)?;
                    return Ok(quote! { crate::baml_bridge::Stream<#value> });
                }
                (Some(ClassCrossing::Prompt), []) => {
                    return Ok(quote! { crate::baml_bridge::Prompt });
                }
                // A host's own value is the host's handle to it.
                (Some(ClassCrossing::HostValue), []) => {
                    return Ok(quote! { crate::baml_bridge::HostValue });
                }
                (
                    Some(
                        ClassCrossing::FunctionSpec
                        | ClassCrossing::Stream
                        | ClassCrossing::Prompt
                        | ClassCrossing::HostValue,
                    ),
                    _,
                ) => {
                    return Err(unsupported(&format!(
                        "`{name}` with {} type arguments",
                        args.len()
                    )));
                }
                (Some(ClassCrossing::Media(kind)), _) => {
                    return Err(unsupported(&format!("media wrapper `{name}` ({kind})")));
                }
                (Some(ClassCrossing::Fields | ClassCrossing::Opaque) | None, _) => {}
            }
            // The builtin opaque host-error class is the Rust surface of an
            // opaque host throw: it maps to `baml_bridge::HostCallable` (the
            // erased default), not an emitted class — it never appears in the
            // generated crate.
            if name.to_string() == "baml.errors.HostCallable" {
                return Ok(quote! { crate::baml_bridge::HostCallable });
            }
            if !ctx.analysis.is_emitted(name) {
                return Err(Unsupported {
                    reason: format!("references skipped or unknown type `{name}`"),
                });
            }
            let mut path = type_path(name, ctx.analysis);
            // A generic instantiation carries its concrete type arguments as
            // `<A, B, …>`. They are stored inline in the class (not behind a
            // heap-indirected container), so a same-SCC argument still boxes.
            if !args.is_empty() {
                let translated = args
                    .iter()
                    .map(|arg| translate_inner(arg, ctx, false))
                    .collect::<Result<Vec<_>, _>>()?;
                path = quote! { #path<#(#translated),*> };
            }
            let boxed = !under_heap
                && ctx
                    .boxing_for
                    .is_some_and(|owner| ctx.analysis.needs_box(owner, name));
            if boxed {
                Ok(quote! { ::std::boxed::Box<#path> })
            } else {
                Ok(path)
            }
        }
        // A specific enum variant used as a type (`Sentiment.Positive`)
        // drops its variant tag and translates to the enum itself — Rust
        // has no variant-level types, and the value is a `Sentiment`.
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            if !ctx.analysis.is_emitted(name) {
                return Err(Unsupported {
                    reason: format!("references skipped or unknown type `{name}`"),
                });
            }
            Ok(type_path(name, ctx.analysis))
        }
        Ty::Media(kind) => Err(unsupported(&format!("media ({kind})"))),
        Ty::TypeAlias(name) if is_canonical_json(name) => Ok(quote! { crate::baml_bridge::Json }),
        // Alias references stay nominal in the pool. A Rust `type` alias is
        // transparent, so the reference resolves to the underlying type's
        // conversions; it also holds its target inline, so on a containment
        // cycle it is boxed like a class reference.
        Ty::TypeAlias(name) => {
            if !ctx.analysis.is_emitted(name) {
                return Err(Unsupported {
                    reason: format!("references skipped or unknown type `{name}`"),
                });
            }
            let path = type_path(name, ctx.analysis);
            let boxed = !under_heap
                && ctx
                    .boxing_for
                    .is_some_and(|owner| ctx.analysis.needs_box(owner, name));
            if boxed {
                Ok(quote! { ::std::boxed::Box<#path> })
            } else {
                Ok(path)
            }
        }
        // A TypeVar naming one of the enclosing generic function's own
        // `<...>` params translates to that Rust generic parameter. The
        // bound (`T: BamlValue`) is attached at the binding's signature,
        // not here. A TypeVar not in scope (e.g. a class-level param, or a
        // stray) is unsupported so the enclosing symbol skips loudly.
        Ty::TypeVar(name) => {
            let name = name.as_str();
            // An interface trait's own `Self`.
            if name == "Self" && ctx.generic_params.iter().any(|param| param == name) {
                return Ok(quote! { Self });
            }
            if ctx.generic_params.iter().any(|param| param == name) {
                let ident = idents::ident(name);
                Ok(quote! { #ident })
            } else {
                Err(unsupported(&format!(
                    "type variable `{name}` (not a function type parameter)"
                )))
            }
        }
        // `T.Item` over one of the function's own type parameters, on an
        // interface emitted as a trait: `T::Item` (`<T as Source>::Item`
        // where two of `T`'s bounds declare `Item`).
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } if ctx.analysis.is_emitted(&interface.name)
            && matches!(base.as_ref(), Ty::TypeVar(param)
                if ctx.generic_params.iter().any(|p| p == param.as_str())) =>
        {
            let Ty::TypeVar(param) = base.as_ref() else {
                unreachable!("matched a type parameter")
            };
            let param_ident = if param.as_str() == "Self" {
                quote! { Self }
            } else {
                let ident = idents::ident(param.as_str());
                quote! { #ident }
            };
            let member_ident = idents::ident(member.as_str());
            if crate::projections::is_ambiguous(param.as_str(), member.as_str()) {
                let interface = type_path(&interface.name, ctx.analysis);
                Ok(quote! { <#param_ident as #interface>::#member_ident })
            } else {
                Ok(quote! { #param_ident::#member_ident })
            }
        }
        // The native back end carries an `unknown` self-describing, as the
        // runtime's dynamic `Value`.
        Ty::Unknown | Ty::AssociatedTypeProjection { .. }
            if ctx.analysis.backend == crate::Backend::Native =>
        {
            Ok(quote! { crate::baml_bridge::Value })
        }
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } => Err(unsupported("unknown")),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            let mut argument_types = Vec::with_capacity(params.len());
            for parameter in params {
                let translated = translate_inner(&parameter.ty, ctx, true)?;
                argument_types.push(
                    if matches!(parameter.mode, CodegenFunctionParamMode::Optional) {
                        quote! { crate::baml_bridge::OptionalArg<#translated> }
                    } else {
                        translated
                    },
                );
            }
            let arguments = match argument_types.as_slice() {
                [] => quote! { () },
                values => quote! { (#(#values,)*) },
            };
            let ret = translate_inner(ret, ctx, true)?;
            let throws = match throws.as_ref() {
                Ty::Never => quote! { ::core::convert::Infallible },
                ty => translate_inner(ty, ctx, true)?,
            };
            Ok(quote! { crate::baml_bridge::BamlFunction<#arguments, #ret, #throws> })
        }
        Ty::Future(value, throws) if ctx.analysis.backend == crate::Backend::Native => {
            let val_ref = crate::bridge3::ref_ty(value, ctx)?;
            let throws_ty = match throws.as_ref() {
                Ty::Never => quote! { ::core::convert::Infallible },
                t => translate_throws(t, ctx)
                    .unwrap_or_else(|_| quote! { crate::baml_bridge::Value }),
            };
            Ok(quote! { crate::baml_bridge::FutureRef<#val_ref, #throws_ty> })
        }
        Ty::Future(..) => Err(unsupported("future handle")),
        Ty::Interface(..) => Err(unsupported("interface")),
        Ty::Type => Err(unsupported("type metatype")),
        Ty::Resource => Err(unsupported("resource handle")),
        Ty::PromptAst => Err(unsupported("prompt AST")),
        // The uninhabited type: never appears as a field/param/return type
        // (throws-nothing is `throws: None`, handled before translation).
        Ty::Never => Err(unsupported("never")),
    }
}

fn arm_holds_inline(arm: &Ty, owner: &Name, analysis: &Analysis) -> bool {
    match arm {
        Ty::Class(name, _) | Ty::TypeAlias(name) => analysis.needs_box(owner, name),
        Ty::Tuple(items) | Ty::Union(items) => items
            .iter()
            .any(|item| arm_holds_inline(item, owner, analysis)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use baml_sdkgen_types::{Class, ClassProperty, NamingConvention, Origin, Symbol, SymbolPool};
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::analyze::analyze;

    /// Tests that exercise non-union translation share an empty registry
    /// and the crate-root leaf.
    static NO_UNIONS: LazyLock<UnionRegistry> = LazyLock::new(UnionRegistry::default);

    fn name(pkg: &str, ns: &[&str], leaf: &str) -> Name {
        Name::new(
            baml_base::Name::new(pkg),
            ns.iter().map(|s| baml_base::Name::new(*s)).collect(),
            baml_base::Name::new(leaf),
        )
    }

    fn class(n: &Name, fields: Vec<(&str, Ty)>) -> Symbol {
        Symbol::Class(Class {
            crossing: baml_sdkgen_types::ClassCrossing::Fields,
            name: n.clone(),
            generic_params: Vec::new(),
            docstring: None,
            properties: fields
                .into_iter()
                .map(|(field, ty)| ClassProperty {
                    name: baml_base::Name::new(field),
                    docstring: None,
                    ty,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                })
                .collect(),
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: Origin {
                source_file_path: "main.baml".to_string(),
                span_start: 0,
            },
            json_omit_nulls: false,
        })
    }

    fn empty_analysis() -> Analysis {
        analyze(&SymbolPool::default(), NamingConvention::PreserveCase).0
    }

    fn rendered(ty: &Ty) -> String {
        let analysis = empty_analysis();
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        translate(ty, &ctx)
            .map(|t| t.to_string())
            .unwrap_or_else(|u| panic!("expected {ty} to translate, got: {}", u.reason))
    }

    fn rendered_throws(ty: &Ty, pool: &SymbolPool) -> String {
        let (analysis, warnings) = analyze(pool, NamingConvention::PreserveCase);
        assert!(warnings.is_empty(), "unexpected analysis warnings");
        let unions = crate::unions::collect(pool, &analysis);
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &unions,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        translate_throws(ty, &ctx)
            .map(|t| t.to_string())
            .unwrap_or_else(|u| panic!("expected throws {ty} to translate, got: {}", u.reason))
    }

    fn open_interface() -> Ty {
        Ty::Interface(name("user", &[], "OpenError"), Box::new([]), Box::new([]))
    }

    fn concrete_or_open_interface() -> Ty {
        Ty::Union(Box::new([Ty::Int, open_interface()]))
    }

    #[test]
    fn throws_with_no_representable_union_arms_is_infallible() {
        let throws = Ty::Union(Box::new([open_interface()]));
        assert_eq!(
            rendered_throws(&throws, &SymbolPool::default()),
            ":: core :: convert :: Infallible"
        );
    }

    #[test]
    fn throws_filtering_recurses_through_lists_and_maps() {
        let list = Ty::List(Box::new(concrete_or_open_interface()));
        let map = Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(concrete_or_open_interface()),
        };
        let pool = SymbolPool::default();

        assert_eq!(
            rendered_throws(&list, &pool),
            ":: std :: vec :: Vec < :: core :: primitive :: i64 >"
        );
        assert_eq!(
            rendered_throws(&map, &pool),
            "crate :: baml_bridge :: Map < :: std :: string :: String , :: core :: primitive :: i64 >"
        );
    }

    #[test]
    fn throws_filtering_recurses_through_class_arguments() {
        let envelope = name("user", &[], "Envelope");
        let mut envelope_symbol = class(
            &envelope,
            vec![(
                "value",
                Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                    0,
                    baml_base::Name::new("T"),
                )),
            )],
        );
        let Symbol::Class(envelope_class) = &mut envelope_symbol else {
            unreachable!()
        };
        envelope_class.generic_params = vec![baml_base::Name::new("T")];
        let pool = SymbolPool::from([(envelope.clone(), envelope_symbol)]);
        let throws = Ty::Class(envelope, Box::new([concrete_or_open_interface()]));

        assert_eq!(
            rendered_throws(&throws, &pool),
            "crate :: Envelope < :: core :: primitive :: i64 >"
        );
    }

    #[test]
    fn primitives() {
        assert_eq!(rendered(&Ty::Int), ":: core :: primitive :: i64");
        assert_eq!(rendered(&Ty::String), ":: std :: string :: String");
        assert_eq!(rendered(&Ty::Null), "()");
        assert_eq!(rendered(&Ty::Bigint), "crate :: baml_bridge :: BigInt");
        assert_eq!(
            rendered(&Ty::Uint8Array),
            ":: std :: vec :: Vec < :: core :: primitive :: u8 >"
        );
    }

    #[test]
    fn literals_widen_to_their_base_primitive() {
        assert_eq!(
            rendered(&Ty::Literal(
                baml_base::Literal::String("hello world".into()),
                baml_sdkgen_types::Freshness::Regular,
            )),
            ":: std :: string :: String"
        );
        assert_eq!(
            rendered(&Ty::Literal(
                baml_base::Literal::Int(42),
                baml_sdkgen_types::Freshness::Regular,
            )),
            ":: core :: primitive :: i64"
        );
    }

    #[test]
    fn null_union_is_option_in_either_arm_order() {
        let expected = ":: std :: option :: Option < :: core :: primitive :: i64 >";
        assert_eq!(
            rendered(&Ty::Union(Box::new([Ty::Int, Ty::Null]))),
            expected
        );
        assert_eq!(
            rendered(&Ty::Union(Box::new([Ty::Null, Ty::Int]))),
            expected
        );
    }

    #[test]
    fn string_keyed_maps_translate_and_other_keys_fail_closed() {
        assert_eq!(
            rendered(&Ty::Map {
                key: Box::new(Ty::String),
                value: Box::new(Ty::Int)
            }),
            "crate :: baml_bridge :: Map < :: std :: string :: String , :: core :: primitive :: i64 >"
        );
        let analysis = empty_analysis();
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        let enum_keyed = Ty::Map {
            key: Box::new(Ty::Enum(name("user", &[], "Color"))),
            value: Box::new(Ty::Int),
        };
        assert!(translate(&enum_keyed, &ctx).is_err());
    }

    #[test]
    fn non_null_unions_are_unsupported() {
        let analysis = empty_analysis();
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        assert!(translate(&Ty::Union(Box::new([Ty::Int, Ty::String])), &ctx).is_err());
        assert!(translate(&Ty::Union(Box::new([Ty::Int, Ty::String, Ty::Null])), &ctx).is_err());
    }

    #[test]
    fn emitted_nominals_render_as_absolute_paths() {
        let resume = name("user", &["lorem"], "Resume");
        let pool =
            SymbolPool::from([(resume.clone(), class(&resume, vec![("title", Ty::String)]))]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(warnings.is_empty());
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        assert_eq!(
            translate(&Ty::Class(resume, Box::new([])), &ctx)
                .unwrap()
                .to_string(),
            "crate :: lorem :: Resume"
        );
    }

    #[test]
    fn references_to_skipped_types_fail_closed() {
        // `Bad` has a media field, so it is skipped; a reference to it
        // must not translate.
        let bad = name("user", &[], "Bad");
        let pool = SymbolPool::from([(
            bad.clone(),
            class(&bad, vec![("m", Ty::Media(baml_base::MediaKind::Image))]),
        )]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert_eq!(warnings.len(), 1);
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        assert!(translate(&Ty::Class(bad, Box::new([])), &ctx).is_err());
    }

    #[test]
    fn same_scc_fields_box_outside_heap_containers() {
        // tree.left: tree? boxes; tree.items: tree[] does not (Vec is
        // already heap-indirected).
        let tree = name("user", &[], "Tree");
        let optional_self = Ty::Union(Box::new([Ty::Class(tree.clone(), Box::new([])), Ty::Null]));
        let self_list = Ty::List(Box::new(Ty::Class(tree.clone(), Box::new([]))));
        let pool = SymbolPool::from([(
            tree.clone(),
            class(
                &tree,
                vec![
                    ("left", optional_self.clone()),
                    ("items", self_list.clone()),
                ],
            ),
        )]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(warnings.is_empty());
        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: Some(&tree),
            generic_params: &[],
        };
        assert_eq!(
            translate(&optional_self, &ctx).unwrap().to_string(),
            ":: std :: option :: Option < :: std :: boxed :: Box < crate :: Tree > >"
        );
        assert_eq!(
            translate(&self_list, &ctx).unwrap().to_string(),
            ":: std :: vec :: Vec < crate :: Tree >"
        );
    }

    #[test]
    fn mutually_recursive_classes_box_in_both_directions() {
        let a = name("user", &[], "A");
        let b = name("user", &[], "B");
        let a_field = Ty::Union(Box::new([Ty::Class(b.clone(), Box::new([])), Ty::Null]));
        let b_field = Ty::Union(Box::new([Ty::Class(a.clone(), Box::new([])), Ty::Null]));
        let pool = SymbolPool::from([
            (a.clone(), class(&a, vec![("b", a_field)])),
            (b.clone(), class(&b, vec![("a", b_field)])),
        ]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(warnings.is_empty());
        assert!(analysis.needs_box(&a, &b));
        assert!(analysis.needs_box(&b, &a));
    }

    #[test]
    fn acyclic_references_do_not_box() {
        let inner = name("user", &[], "Inner");
        let outer = name("user", &[], "Outer");
        let pool = SymbolPool::from([
            (inner.clone(), class(&inner, vec![("x", Ty::Int)])),
            (
                outer.clone(),
                class(
                    &outer,
                    vec![("inner", Ty::Class(inner.clone(), Box::new([])))],
                ),
            ),
        ]);
        let (analysis, _) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(!analysis.needs_box(&outer, &inner));
    }

    #[test]
    fn transitively_poisoned_classes_skip_with_a_warning() {
        // Bad (media field) poisons Holder, which references it.
        let bad = name("user", &[], "Bad");
        let holder = name("user", &[], "Holder");
        let pool = SymbolPool::from([
            (
                bad.clone(),
                class(&bad, vec![("m", Ty::Media(baml_base::MediaKind::Image))]),
            ),
            (
                holder.clone(),
                class(&holder, vec![("bad", Ty::Class(bad.clone(), Box::new([])))]),
            ),
        ]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(!analysis.is_emitted(&bad));
        assert!(!analysis.is_emitted(&holder));
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .any(|w| w.fqn == "user.Holder" && w.reason.contains("user.Bad")),
            "holder should name its poisoned dependency"
        );
    }

    fn alias(n: &Name, resolves_to: Ty, recursive: bool) -> Symbol {
        Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
            name: n.clone(),
            resolves_to,
            recursive,
            origin: Origin {
                source_file_path: "main.baml".to_string(),
                span_start: 0,
            },
        })
    }

    #[test]
    fn emitted_alias_references_resolve_and_inline_recursive_aliases_fail_closed() {
        let plain = name("user", &["aliases"], "StringList");
        let recursive = name("user", &["aliases"], "RecList");
        let pool = SymbolPool::from([
            (
                plain.clone(),
                alias(&plain, Ty::List(Box::new(Ty::String)), false),
            ),
            // `type RecList = (RecList, int)`: held inline, no finite size.
            (
                recursive.clone(),
                alias(
                    &recursive,
                    Ty::Tuple(Box::new([Ty::TypeAlias(recursive.clone()), Ty::Int])),
                    true,
                ),
            ),
        ]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(analysis.is_emitted(&plain));
        assert!(!analysis.is_emitted(&recursive));
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].reason.contains("held inline"),
            "{}",
            warnings[0].reason
        );

        let ctx = TyCtx {
            analysis: &analysis,
            unions: &NO_UNIONS,
            leaf: &[],
            fallback_leaves: &[],
            boxing_for: None,
            generic_params: &[],
        };
        assert_eq!(
            translate(&Ty::TypeAlias(plain), &ctx).unwrap().to_string(),
            "crate :: aliases :: StringList"
        );
        assert!(translate(&Ty::TypeAlias(recursive), &ctx).is_err());
    }

    #[test]
    fn classes_with_recursive_alias_fields_skip_transitively() {
        let rec = name("user", &[], "RecList");
        let container = name("user", &[], "AliasContainer");
        let pool = SymbolPool::from([
            // `type RecList = (RecList, int)`: held inline, skipped.
            (
                rec.clone(),
                alias(
                    &rec,
                    Ty::Tuple(Box::new([Ty::TypeAlias(rec.clone()), Ty::Int])),
                    true,
                ),
            ),
            (
                container.clone(),
                class(&container, vec![("rec_field", Ty::TypeAlias(rec.clone()))]),
            ),
        ]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(!analysis.is_emitted(&container));
        assert!(
            warnings
                .iter()
                .any(|w| w.fqn == "user.AliasContainer" && w.reason.contains("user.RecList")),
            "container should name its poisoned alias dependency"
        );
    }

    #[test]
    fn module_segment_colliding_with_type_name_is_renamed() {
        // Type `foo` at the root + namespace `foo` — the module segment
        // yields, keeping the type's name intact.
        let foo_type = name("user", &[], "foo");
        let in_foo_ns = name("user", &["foo"], "X");
        let pool = SymbolPool::from([
            (foo_type.clone(), class(&foo_type, vec![("x", Ty::Int)])),
            (in_foo_ns.clone(), class(&in_foo_ns, vec![("y", Ty::Int)])),
        ]);
        let (analysis, warnings) = analyze(&pool, NamingConvention::PreserveCase);
        assert!(warnings.is_empty());
        assert_eq!(
            translate(
                &Ty::Class(in_foo_ns, Box::new([])),
                &TyCtx {
                    analysis: &analysis,
                    unions: &NO_UNIONS,
                    leaf: &[],
                    fallback_leaves: &[],
                    boxing_for: None,
                    generic_params: &[],
                }
            )
            .unwrap()
            .to_string(),
            "crate :: foo_ :: X"
        );
    }
}
