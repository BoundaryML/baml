//! Building a type from the [`TypeDesc`] a program or an image carries.

use baml_type::{
    Freshness, Literal, Name, RealizedFunctionParamTy, RealizedTy, TyTemplate,
    TyTemplateFunctionParamTy, TyTemplateInterface,
};
use bex2_heap_types::{HeadKind, ImageTypeId, TypeDesc, TypeHead};

macro_rules! type_builder {
    ($(#[$doc:meta])* fn $name:ident -> $Ty:ident<$Param:ident>, |$head:ident, $child:ident| { $($symbolic:tt)* }) => {
        $(#[$doc])*
        pub(crate) fn $name<Head: Copy, E>(
            desc: &TypeDesc<Head>,
            $head: impl Fn(HeadKind, Head) -> Result<TypeHead, E>,
            $child: impl Fn(ImageTypeId) -> Result<$Ty<TypeHead>, E>,
        ) -> Result<$Ty<TypeHead>, E> {
            let boxed = |id: ImageTypeId| $child(id).map(Box::new);
            let all = |ids: &[ImageTypeId]| -> Result<Box<[_]>, E> {
                ids.iter().map(|&id| $child(id)).collect()
            };
            let named = |entries: &[(String, ImageTypeId)]| -> Result<Box<[_]>, E> {
                entries
                    .iter()
                    .map(|(name, id)| Ok((Name::new(name), $child(*id)?)))
                    .collect()
            };
            let literal = |literal| $Ty::Literal(literal, Freshness::Regular);
            Ok(match desc {
                TypeDesc::Null => $Ty::Null,
                TypeDesc::Bool => $Ty::Bool,
                TypeDesc::Int => $Ty::Int,
                TypeDesc::Float => $Ty::Float,
                TypeDesc::String => $Ty::String,
                TypeDesc::Bytes => $Ty::Uint8Array,
                TypeDesc::BigInt => $Ty::Bigint,
                TypeDesc::Class { class, type_args } => {
                    $Ty::Class($head(HeadKind::Class, *class)?, all(type_args)?)
                }
                TypeDesc::Enum(of) => $Ty::Enum($head(HeadKind::Enum, *of)?),
                TypeDesc::EnumVariant { of, name } => {
                    $Ty::EnumVariant($head(HeadKind::Enum, *of)?, Name::new(name))
                }
                TypeDesc::Interface {
                    interface,
                    type_args,
                    assoc_bindings,
                } => $Ty::Interface(
                    $head(HeadKind::Interface, *interface)?,
                    all(type_args)?,
                    named(assoc_bindings)?,
                ),
                TypeDesc::TypeAlias(alias) => $Ty::TypeAlias($head(HeadKind::TypeAlias, *alias)?),
                TypeDesc::Array(elem) => $Ty::List(boxed(*elem)?),
                TypeDesc::Map { key, value } => $Ty::Map {
                    key: boxed(*key)?,
                    value: boxed(*value)?,
                },
                TypeDesc::Tuple(elems) => $Ty::Tuple(all(elems)?),
                TypeDesc::Optional(inner) => $Ty::optional($child(*inner)?),
                TypeDesc::Union(members) => $Ty::Union(all(members)?),
                TypeDesc::LiteralInt(value) => literal(Literal::Int(*value)),
                TypeDesc::LiteralBool(value) => literal(Literal::Bool(*value)),
                TypeDesc::LiteralString(value) => literal(Literal::String(value.clone())),
                TypeDesc::LiteralFloat(bits) => {
                    literal(Literal::Float(f64::from_bits(*bits).to_string()))
                }
                TypeDesc::LiteralBigInt(value) => parse_decimal_bigint_lean(value)
                    .map_or($Ty::Bigint, |value| literal(Literal::Bigint(value))),
                TypeDesc::Function {
                    params,
                    ret,
                    throws,
                } => $Ty::Function {
                    params: params
                        .iter()
                        .map(|param| {
                            Ok($Param {
                                name: param.name.as_deref().map(Name::new),
                                ty: $child(param.ty)?,
                                mode: param.mode,
                            })
                        })
                        .collect::<Result<_, E>>()?,
                    ret: boxed(*ret)?,
                    throws: boxed(*throws)?,
                },
                TypeDesc::Future { ok, throws } => $Ty::Future(boxed(*ok)?, boxed(*throws)?),
                TypeDesc::Resource => $Ty::Resource,
                TypeDesc::PromptAst => $Ty::PromptAst,
                TypeDesc::Unknown => $Ty::Unknown,
                TypeDesc::Never => $Ty::Never,
                TypeDesc::Type => $Ty::Type,
                $($symbolic)*
            })
        }
    };
}

type_builder! {
    fn build_ty_template -> TyTemplate<TyTemplateFunctionParamTy>, |head, child| {
        TypeDesc::TypeArgRef(slot) => TyTemplate::TypeArgRef(*slot),
        TypeDesc::AssociatedTypeProjection {
            base,
            interface,
            interface_args,
            interface_assoc,
            member,
        } => TyTemplate::AssociatedTypeProjection {
            base: Box::new(child(*base)?),
            interface: Box::new(TyTemplateInterface {
                name: head(HeadKind::Interface, *interface)?,
                generics: interface_args
                    .iter()
                    .map(|&id| child(id))
                    .collect::<Result<_, E>>()?,
                associated_types: interface_assoc
                    .iter()
                    .map(|(name, id)| Ok((Name::new(name), child(*id)?)))
                    .collect::<Result<_, E>>()?,
            }),
            member: Name::new(member),
        },
    }
}

type_builder! {
    /// A part that only means something in a template is `unknown`.
    fn build_realized_ty -> RealizedTy<RealizedFunctionParamTy>, |head, child| {
        TypeDesc::TypeArgRef(_) | TypeDesc::AssociatedTypeProjection { .. } => RealizedTy::Unknown,
    }
}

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
