use std::collections::BTreeSet;

use baml_sdkgen_types::{Name, Symbol, SymbolPool, Ty};

use crate::names::NameTable;

pub(crate) fn ruby_type(ty: &Ty, supported: &BTreeSet<Name>, names: &NameTable) -> Option<String> {
    ruby_type_with_params(ty, supported, names, &[])
}

pub(crate) fn ruby_type_with_params(
    ty: &Ty,
    supported: &BTreeSet<Name>,
    names: &NameTable,
    params: &[String],
) -> Option<String> {
    render(ty, supported, names, false, params, None)
}

pub(crate) fn ruby_input_type(
    ty: &Ty,
    supported: &BTreeSet<Name>,
    names: &NameTable,
    _pool: &SymbolPool,
    params: &[String],
) -> Option<String> {
    render(ty, supported, names, true, params, None)
}

pub(crate) fn ruby_alias_type(
    ty: &Ty,
    pool: &SymbolPool,
    supported: &BTreeSet<Name>,
    names: &NameTable,
) -> Option<String> {
    render_alias(ty, pool, supported, names, false)
}

pub(crate) fn ruby_input_alias_type(
    ty: &Ty,
    pool: &SymbolPool,
    supported: &BTreeSet<Name>,
    names: &NameTable,
) -> Option<String> {
    render_alias(ty, pool, supported, names, true)
}

fn render_alias(
    ty: &Ty,
    pool: &SymbolPool,
    supported: &BTreeSet<Name>,
    names: &NameTable,
    input: bool,
) -> Option<String> {
    let Ty::TypeAlias(name) = ty else {
        return None;
    };
    let Symbol::TypeAlias(alias) = pool.get(name)? else {
        return None;
    };
    render(&alias.resolves_to, supported, names, input, &[], Some(name))
}

fn render(
    ty: &Ty,
    supported: &BTreeSet<Name>,
    names: &NameTable,
    input: bool,
    type_params: &[String],
    owner: Option<&Name>,
) -> Option<String> {
    let mut child = |ty: &Ty| render(ty, supported, names, input, type_params, owner);
    // Sorbet type members are invariant. A Box[Float] must stay a Box[Float] in both directions.
    let invariant = |ty: &Ty| render(ty, supported, names, false, type_params, owner);
    Some(match ty {
        // The pool also defines baml.String and baml.Float; do not resolve to those wrappers.
        Ty::Literal(baml_base::Literal::String(_), ..) => "::String".into(),
        Ty::Literal(baml_base::Literal::Int(_) | baml_base::Literal::Bigint(_), ..) => {
            "::Integer".into()
        }
        Ty::Literal(baml_base::Literal::Float(_), ..) => return None,
        Ty::Literal(baml_base::Literal::Bool(_), ..) => "::T::Boolean".into(),
        Ty::String => "::String".into(),
        Ty::Int | Ty::Bigint => "::Integer".into(),
        // Sorbet rejects Integer for Float; the SDK widens integer inputs.
        Ty::Float if input => "::T.any(::Float, ::Integer)".into(),
        Ty::Float => "::Float".into(),
        Ty::Uint8Array => "::String".into(),
        Ty::Media(kind) => match kind {
            baml_base::MediaKind::Image => "::Baml::Image",
            baml_base::MediaKind::Audio => "::Baml::Audio",
            baml_base::MediaKind::Video => "::Baml::Video",
            baml_base::MediaKind::Pdf => "::Baml::Pdf",
            baml_base::MediaKind::Generic => "::Baml::Media",
        }
        .into(),
        Ty::Bool => "::T::Boolean".into(),
        Ty::Null => "::NilClass".into(),
        // JSON is a recursive Ruby value, not a generated wrapper.
        Ty::TypeAlias(name) if name.to_string() == "baml.json.json" => "::T.untyped".into(),
        Ty::Never => "::T.noreturn".into(),
        Ty::Function { params, ret, .. } => {
            // BAML supplies arguments to a Ruby callback. Ruby supplies them to a returned closure.
            let params = params
                .iter()
                .enumerate()
                .map(|(index, param)| {
                    let ty = render(&param.ty, supported, names, !input, type_params, owner)?;
                    Some(format!("arg{index}: {ty}"))
                })
                .collect::<Option<Vec<_>>>()?;
            let builder = if params.is_empty() {
                "::T.proc".into()
            } else {
                format!("::T.proc.params({})", params.join(", "))
            };
            format!(
                "::T.any({builder}.returns({}), ::Baml::Closure)",
                child(ret)?
            )
        }
        Ty::TypeVar(param) => type_params
            .get(param.index() as usize)
            .cloned()
            .unwrap_or_else(|| "::T.untyped".into()),
        Ty::List(t) => format!("::T::Array[{}]", child(t)?),
        // A tuple crosses as a frozen Array; Sorbet types it by position.
        Ty::Tuple(items) => format!(
            "[{}]",
            items
                .iter()
                .map(&mut child)
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        ),
        Ty::Map { key, value } => format!("::T::Hash[{}, {}]", child(key)?, child(value)?),
        // A host's own value (`baml.host.Value`) comes back as the same Ruby object.
        Ty::Class(n, _) if is_host_value(n) => "::T.untyped".into(),
        Ty::Class(n, args) if n.to_string() == "ai.stream.Stream" && args.len() == 1 => {
            format!("::Baml::Stream[{}]", invariant(&args[0])?)
        }
        // An unsupported output type still gets its spec; only `call` is untyped.
        Ty::Class(n, args) if n.to_string() == "ai.FunctionSpec" && args.len() == 1 => format!(
            "::Baml::FunctionSpec[{}]",
            child(&args[0]).unwrap_or_else(|| "::T.untyped".into())
        ),
        Ty::Class(n, args) if supported.contains(n) => {
            let base = format!("::{}", names.qualified(n));
            if args.is_empty() {
                base
            } else {
                format!(
                    "{base}[{}]",
                    args.iter()
                        .map(invariant)
                        .collect::<Option<Vec<_>>>()?
                        .join(", ")
                )
            }
        }
        Ty::Enum(n) | Ty::EnumVariant(n, _) if supported.contains(n) => {
            format!("::{}", names.qualified(n))
        }
        Ty::TypeAlias(n) if supported.contains(n) => {
            let qualified = if input {
                names.input_qualified(n)
            } else {
                names.qualified(n)
            };
            // Sorbet cannot resolve cyclic aliases. Widen edges within the
            // owner's cycle, including self back-edges, without expanding it.
            // An alias that merely reaches a cycle stays named and lazy.
            // Runtime descriptors retain the exact recursive types.
            if owner.is_some_and(|owner| names.same_alias_component(owner, n)) {
                "::T.untyped".into()
            } else {
                format!("::{qualified}")
            }
        }
        Ty::Union(items) => {
            let mut types = items.iter().map(&mut child).collect::<Option<Vec<_>>>()?;
            // Literal unions often project several members to the same Ruby type.
            let mut seen = BTreeSet::new();
            types.retain(|t| seen.insert(t.clone()));
            if types.iter().any(|t| t == "::T.untyped") {
                return Some("::T.untyped".into());
            }
            match types.as_slice() {
                [] => "::T.noreturn".into(),
                [only] => only.clone(),
                [a, b] if a == "::NilClass" || b == "::NilClass" => {
                    format!("::T.nilable({})", if a == "::NilClass" { b } else { a })
                }
                _ => format!("::T.any({})", types.join(", ")),
            }
        }
        _ => return None,
    })
}

/// `baml.host.Value`: a value the host sent, which BAML holds but cannot read.
pub(crate) fn is_host_value(name: &Name) -> bool {
    name.to_string() == "baml.host.Value"
}
