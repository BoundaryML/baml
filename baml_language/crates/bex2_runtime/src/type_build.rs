//! Building a type from its [`TypeDesc`], for the static program and for a
//! grafted package alike.

use baml_type::{
    Freshness, Literal, Name, TyTemplate, TyTemplateFunctionParamTy, TyTemplateInterface,
};
use bex2_heap_types::{ImageTypeId, TypeDesc, TypeHead};

/// Parses an ASCII base-10 integer into a `num_bigint::BigInt` via a tiny
/// base-10 limb loop rather than `str::parse`, avoiding pulling Karatsuba /
/// Toom-Cook multiplication (`num_bigint::biguint::multiplication::mac3`,
/// ~11 KiB) into every wasm32 binary.
fn parse_decimal_bigint_lean(raw: &str) -> Option<num_bigint::BigInt> {
    let (neg, digits) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw.strip_prefix('+').unwrap_or(raw)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut limbs: Vec<u32> = Vec::new();
    for b in digits.bytes() {
        let mut carry = u64::from(b - b'0');
        for limb in &mut limbs {
            let v = u64::from(*limb) * 10 + carry;
            #[allow(clippy::cast_possible_truncation)]
            {
                *limb = v as u32;
            }
            carry = v >> 32;
        }
        if carry != 0 {
            #[allow(clippy::cast_possible_truncation)]
            limbs.push(carry as u32);
        }
    }
    let sign = if limbs.is_empty() {
        num_bigint::Sign::NoSign
    } else if neg {
        num_bigint::Sign::Minus
    } else {
        num_bigint::Sign::Plus
    };
    Some(num_bigint::BigInt::from_slice(sign, &limbs))
}

/// Builds the type `desc` describes. `child` gives its component types and
/// `resolve` the declarations it names, which is all that differs between the
/// static program and a grafted package.
pub(crate) fn build_ty_template<Head, E>(
    desc: &TypeDesc<Head>,
    child: &mut impl FnMut(ImageTypeId) -> Result<TyTemplate<TypeHead>, E>,
    resolve: &mut impl FnMut(&Head) -> Result<TypeHead, E>,
) -> Result<TyTemplate<TypeHead>, E> {
    Ok(match desc {
        TypeDesc::Null => TyTemplate::Null,
        TypeDesc::Bool => TyTemplate::Bool,
        TypeDesc::Int => TyTemplate::Int,
        TypeDesc::Float => TyTemplate::Float,
        TypeDesc::String => TyTemplate::String,
        TypeDesc::Bytes => TyTemplate::Uint8Array,
        TypeDesc::BigInt => TyTemplate::Bigint,
        TypeDesc::Class { class, type_args } => {
            let head = resolve(class)?;
            let args: Box<[TyTemplate<TypeHead>]> = type_args
                .iter()
                .map(|&a| child(a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            TyTemplate::Class(head, args)
        }
        TypeDesc::Enum(head) => TyTemplate::Enum(resolve(head)?),
        TypeDesc::EnumVariant { of, name } => {
            TyTemplate::EnumVariant(resolve(of)?, Name::new(name))
        }
        TypeDesc::Interface {
            interface,
            type_args,
            assoc_bindings,
        } => {
            let head = resolve(interface)?;
            let args: Box<[TyTemplate<TypeHead>]> = type_args
                .iter()
                .map(|&a| child(a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            let assoc: Box<[(Name, TyTemplate<TypeHead>)]> = assoc_bindings
                .iter()
                .map(|(n, t)| Ok((Name::new(n), child(*t)?)))
                .collect::<Result<Vec<_>, E>>()?
                .into_boxed_slice();
            TyTemplate::Interface(head, args, assoc)
        }
        TypeDesc::TypeAlias(head) => TyTemplate::TypeAlias(resolve(head)?),
        TypeDesc::Array(elem) => TyTemplate::List(Box::new(child(*elem)?)),
        TypeDesc::Map { key, value } => TyTemplate::Map {
            key: Box::new(child(*key)?),
            value: Box::new(child(*value)?),
        },
        TypeDesc::Tuple(elems) => TyTemplate::Tuple(
            elems
                .iter()
                .map(|&e| child(e))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice(),
        ),
        TypeDesc::Optional(inner) => match child(*inner)? {
            TyTemplate::Null => TyTemplate::Null,
            TyTemplate::Union(members) => {
                let mut members = members.into_vec();
                if !members.contains(&TyTemplate::Null) {
                    members.push(TyTemplate::Null);
                }
                TyTemplate::Union(members.into())
            }
            inner => TyTemplate::Union(Box::new([inner, TyTemplate::Null])),
        },
        TypeDesc::Union(members) => TyTemplate::Union(
            members
                .iter()
                .map(|&m| child(m))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice(),
        ),
        TypeDesc::LiteralInt(n) => TyTemplate::Literal(Literal::Int(*n), Freshness::Regular),
        TypeDesc::LiteralBool(b) => TyTemplate::Literal(Literal::Bool(*b), Freshness::Regular),
        TypeDesc::LiteralString(s) => {
            TyTemplate::Literal(Literal::String(s.clone()), Freshness::Regular)
        }
        TypeDesc::LiteralFloat(bits) => TyTemplate::Literal(
            Literal::Float(f64::from_bits(*bits).to_string()),
            Freshness::Regular,
        ),
        TypeDesc::LiteralBigInt(s) => parse_decimal_bigint_lean(s)
            .map_or(TyTemplate::Bigint, |bi| {
                TyTemplate::Literal(Literal::Bigint(bi), Freshness::Regular)
            }),
        TypeDesc::Function {
            params,
            ret,
            throws,
        } => TyTemplate::Function {
            params: params
                .iter()
                .map(|p| {
                    Ok(TyTemplateFunctionParamTy {
                        name: p.name.as_deref().map(Name::new),
                        ty: child(p.ty)?,
                        mode: p.mode,
                    })
                })
                .collect::<Result<Vec<_>, E>>()?
                .into_boxed_slice(),
            ret: Box::new(child(*ret)?),
            throws: Box::new(child(*throws)?),
        },
        TypeDesc::Future { ok, throws } => {
            TyTemplate::Future(Box::new(child(*ok)?), Box::new(child(*throws)?))
        }
        TypeDesc::Resource => TyTemplate::Resource,
        TypeDesc::PromptAst => TyTemplate::PromptAst,
        TypeDesc::Unknown => TyTemplate::Unknown,
        TypeDesc::Never => TyTemplate::Never,
        TypeDesc::Type => TyTemplate::Type,
        TypeDesc::TypeArgRef(slot) => TyTemplate::TypeArgRef(*slot),
        TypeDesc::AssociatedTypeProjection {
            base,
            interface,
            interface_args,
            interface_assoc,
            member,
        } => {
            let generics: Box<[TyTemplate<TypeHead>]> = interface_args
                .iter()
                .map(|&a| child(a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            let associated_types: Box<[(Name, TyTemplate<TypeHead>)]> = interface_assoc
                .iter()
                .map(|(n, t)| Ok((Name::new(n), child(*t)?)))
                .collect::<Result<Vec<_>, E>>()?
                .into_boxed_slice();
            TyTemplate::AssociatedTypeProjection {
                base: Box::new(child(*base)?),
                interface: Box::new(TyTemplateInterface {
                    name: resolve(interface)?,
                    generics,
                    associated_types,
                }),
                member: Name::new(member),
            }
        }
    })
}
