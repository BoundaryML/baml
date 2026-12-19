use baml_type::{Literal, MediaKind, Name, RealizedTy, TypeName, WireHead, WireTy};

use crate::baml_bridge::cffi::{
    BamlTy, BamlTyAssociatedBinding, BamlTyClass, BamlTyEnum, BamlTyEnumVariant, BamlTyFunction,
    BamlTyFunctionParam, BamlTyFunctionParamMode, BamlTyFuture, BamlTyInterface, BamlTyList,
    BamlTyLiteral, BamlTyMap, BamlTyMediaKind, BamlTyOptional, BamlTyPrimitive,
    BamlTyPrimitiveKind, BamlTyTypeAlias, BamlTyUnion, baml_ty::Ty as TyVariant,
    baml_ty_literal::Literal as TyLiteralVariant,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoHead {
    Name(String),
    Live(u64),
    Label(String),
}

impl ProtoHead {
    fn of_name(name: &TypeName) -> Self {
        Self::Name(name.render_dotted(false))
    }
}

pub fn runtime_ty_to_proto_ty(ty: &RealizedTy) -> BamlTy {
    ty_to_proto(ty, &mut ProtoHead::of_name)
}

pub fn wire_ty_to_proto_ty<L: Clone>(
    ty: &WireTy<L>,
    live: &mut impl FnMut(&L) -> ProtoHead,
) -> BamlTy {
    ty_to_proto(ty, &mut |head: &WireHead<L>| match head {
        WireHead::Static(name) => ProtoHead::of_name(name),
        WireHead::Live(reference) => live(reference),
        WireHead::Anonymous(label) => ProtoHead::Label(label.to_string()),
    })
}

fn ty_to_proto<N: Clone>(ty: &RealizedTy<N>, head: &mut impl FnMut(&N) -> ProtoHead) -> BamlTy {
    BamlTy {
        ty: Some(variant(ty, head)),
    }
}

fn primitive(kind: BamlTyPrimitiveKind) -> TyVariant {
    TyVariant::Primitive(BamlTyPrimitive { kind: kind as i32 })
}

fn interface_to_proto<N: Clone>(
    name: &N,
    type_args: &[RealizedTy<N>],
    bindings: &[(Name, RealizedTy<N>)],
    head: &mut impl FnMut(&N) -> ProtoHead,
) -> BamlTyInterface {
    use crate::baml_bridge::cffi::baml_ty_interface::Head as H;
    BamlTyInterface {
        head: Some(match head(name) {
            ProtoHead::Name(name) => H::Name(name),
            ProtoHead::Live(key) => H::Live(key),
            ProtoHead::Label(label) => H::AnonymousLabel(label),
        }),
        type_args: type_args
            .iter()
            .map(|t| ty_to_proto(t, &mut *head))
            .collect(),
        bindings: bindings
            .iter()
            .map(|(n, t)| BamlTyAssociatedBinding {
                name: n.as_str().to_string(),
                ty: Some(ty_to_proto(t, &mut *head)),
            })
            .collect(),
    }
}

fn variant<N: Clone>(ty: &RealizedTy<N>, head: &mut impl FnMut(&N) -> ProtoHead) -> TyVariant {
    match ty {
        RealizedTy::String => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveString),
        RealizedTy::Int => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveInt),
        RealizedTy::Float => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveFloat),
        RealizedTy::Bool => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveBool),
        RealizedTy::Null => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveNull),
        RealizedTy::Uint8Array => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveBytes),
        RealizedTy::Bigint => primitive(BamlTyPrimitiveKind::BamlTyPrimitiveBigint),

        RealizedTy::Class(name, args) => {
            use crate::baml_bridge::cffi::baml_ty_class::Head as H;
            let name = head(name);
            if let ProtoHead::Name(spelled) = &name
                && let Some(kind) = baml_type::ConcreteMediaKind::from_wrapper_class_name(spelled)
            {
                return TyVariant::Media(crate::baml_bridge::cffi::BamlTyMedia {
                    kind: media_kind_to_proto(kind.into()) as i32,
                });
            }
            TyVariant::ClassTy(BamlTyClass {
                head: Some(match name {
                    ProtoHead::Name(name) => H::Name(name),
                    ProtoHead::Live(key) => H::Live(key),
                    ProtoHead::Label(label) => H::AnonymousLabel(label),
                }),
                type_args: args.iter().map(|t| ty_to_proto(t, &mut *head)).collect(),
            })
        }
        RealizedTy::TypeAlias(name) => {
            use crate::baml_bridge::cffi::baml_ty_type_alias::Head as H;
            TyVariant::TypeAlias(BamlTyTypeAlias {
                head: Some(match head(name) {
                    ProtoHead::Name(name) => H::Name(name),
                    ProtoHead::Live(key) => H::Live(key),
                    ProtoHead::Label(label) => H::AnonymousLabel(label),
                }),
                type_args: vec![],
            })
        }
        RealizedTy::Enum(name) => {
            use crate::baml_bridge::cffi::baml_ty_enum::Head as H;
            TyVariant::Enum(BamlTyEnum {
                head: Some(match head(name) {
                    ProtoHead::Name(name) => H::Name(name),
                    ProtoHead::Live(key) => H::Live(key),
                    ProtoHead::Label(label) => H::AnonymousLabel(label),
                }),
            })
        }
        RealizedTy::EnumVariant(name, variant) => {
            use crate::baml_bridge::cffi::baml_ty_enum_variant::Head as H;
            TyVariant::EnumVariant(BamlTyEnumVariant {
                head: Some(match head(name) {
                    ProtoHead::Name(name) => H::Name(name),
                    ProtoHead::Live(key) => H::Live(key),
                    ProtoHead::Label(label) => H::AnonymousLabel(label),
                }),
                variant: variant.as_str().to_string(),
            })
        }

        RealizedTy::List(inner) => TyVariant::List(Box::new(BamlTyList {
            item: Some(Box::new(ty_to_proto(inner, &mut *head))),
        })),
        RealizedTy::Map { key, value, .. } => TyVariant::Map(Box::new(BamlTyMap {
            key: Some(Box::new(ty_to_proto(key, &mut *head))),
            value: Some(Box::new(ty_to_proto(value, &mut *head))),
        })),

        RealizedTy::Union(members) => {
            let has_null = members.iter().any(RealizedTy::is_null);
            let non_null: Vec<&RealizedTy<N>> = members.iter().filter(|m| !m.is_null()).collect();
            if has_null && non_null.len() == 1 {
                TyVariant::Optional(Box::new(BamlTyOptional {
                    inner: Some(Box::new(ty_to_proto(non_null[0], &mut *head))),
                }))
            } else {
                TyVariant::Union(BamlTyUnion {
                    options: members.iter().map(|t| ty_to_proto(t, &mut *head)).collect(),
                })
            }
        }

        RealizedTy::Tuple(elements) => TyVariant::Tuple(crate::baml_bridge::cffi::BamlTyTuple {
            items: elements
                .iter()
                .map(|element| ty_to_proto(element, &mut *head))
                .collect(),
        }),

        RealizedTy::Literal(lit, _) => TyVariant::Literal(literal_to_proto(lit)),
        RealizedTy::Interface(name, args, bindings) => {
            let proto = interface_to_proto(name, args, bindings, head);
            if let Some(crate::baml_bridge::cffi::baml_ty_interface::Head::Name(spelled)) =
                &proto.head
                && spelled == MediaKind::INTERFACE_NAME
            {
                return TyVariant::Media(crate::baml_bridge::cffi::BamlTyMedia {
                    kind: media_kind_to_proto(MediaKind::Generic) as i32,
                });
            }
            TyVariant::Interface(proto)
        }

        RealizedTy::Function {
            params,
            ret,
            throws,
            ..
        } => TyVariant::Function(Box::new(BamlTyFunction {
            generic_params: vec![],
            params: params
                .iter()
                .map(|p| BamlTyFunctionParam {
                    name: p.name.as_ref().map(|n| n.as_str().to_string()),
                    ty: Some(ty_to_proto(&p.ty, &mut *head)),
                    mode: function_param_mode(p.mode) as i32,
                })
                .collect(),
            ret: Some(Box::new(ty_to_proto(ret, &mut *head))),
            throws: Some(Box::new(ty_to_proto(throws, &mut *head))),
        })),
        RealizedTy::Future(value, error) => TyVariant::Future(Box::new(BamlTyFuture {
            value: Some(Box::new(ty_to_proto(value, &mut *head))),
            error: Some(Box::new(ty_to_proto(error, &mut *head))),
        })),
        RealizedTy::Type => TyVariant::MetaType(crate::baml_bridge::cffi::BamlTyMetaType {}),
        RealizedTy::Resource => TyVariant::Resource(crate::baml_bridge::cffi::BamlTyResource {}),
        RealizedTy::PromptAst => TyVariant::PromptAst(crate::baml_bridge::cffi::BamlTyPromptAst {}),
        RealizedTy::Never => TyVariant::Never(crate::baml_bridge::cffi::BamlTyNever {}),
        RealizedTy::Unknown => TyVariant::Unknown(crate::baml_bridge::cffi::BamlTyUnknown {}),
    }
}

fn literal_to_proto(lit: &Literal) -> BamlTyLiteral {
    let literal = match lit {
        Literal::String(s) => TyLiteralVariant::StringValue(s.clone()),
        Literal::Int(i) => TyLiteralVariant::IntValue(*i),
        Literal::Bool(b) => TyLiteralVariant::BoolValue(*b),
        Literal::Bigint(n) => TyLiteralVariant::BigintValue(n.to_string()),
        Literal::Float(s) => TyLiteralVariant::FloatValue(s.clone()),
    };
    BamlTyLiteral {
        literal: Some(literal),
    }
}

fn media_kind_to_proto(kind: MediaKind) -> BamlTyMediaKind {
    match kind {
        MediaKind::Image => BamlTyMediaKind::Image,
        MediaKind::Audio => BamlTyMediaKind::Audio,
        MediaKind::Video => BamlTyMediaKind::Video,
        MediaKind::Pdf => BamlTyMediaKind::Pdf,
        MediaKind::Generic => BamlTyMediaKind::Generic,
    }
}

fn function_param_mode(mode: baml_type::FunctionParamMode) -> BamlTyFunctionParamMode {
    match mode {
        baml_type::FunctionParamMode::Required => BamlTyFunctionParamMode::Required,
        baml_type::FunctionParamMode::Optional => BamlTyFunctionParamMode::Optional,
    }
}

#[cfg(test)]
mod tests {
    use baml_type::{Freshness, Literal, Name, RealizedTy, TypeName};

    use super::runtime_ty_to_proto_ty;
    use crate::{
        baml_bridge::cffi::{
            BamlTy, BamlTyAssociatedBinding, BamlTyAssociatedTypeProjection, BamlTyInterface,
            BamlTyList, BamlTyTypeVar, baml_ty::Ty as TyVariant,
        },
        ty_decode::proto_ty_to_runtime_ty,
    };

    #[track_caller]
    fn assert_roundtrip(rt: &RealizedTy) {
        let proto = runtime_ty_to_proto_ty(rt);
        let back = proto_ty_to_runtime_ty(&proto).expect("decode should succeed");
        assert_eq!(&back, rt, "proto round-trip changed the type");
    }

    #[test]
    fn roundtrip_primitives_and_containers() {
        assert_roundtrip(&RealizedTy::int());
        assert_roundtrip(&RealizedTy::string());
        assert_roundtrip(&RealizedTy::list(RealizedTy::int()));
        assert_roundtrip(&RealizedTy::Map {
            key: Box::new(RealizedTy::string()),
            value: Box::new(RealizedTy::list(RealizedTy::int())),
        });
    }

    #[test]
    fn unrealized_wire_types_are_refused() {
        let type_var = BamlTy {
            ty: Some(TyVariant::TypeVar(BamlTyTypeVar {
                name: "T".to_string(),
                index: 0,
            })),
        };
        let nested = BamlTy {
            ty: Some(TyVariant::List(Box::new(BamlTyList {
                item: Some(Box::new(type_var.clone())),
            }))),
        };
        let projection = BamlTy {
            ty: Some(TyVariant::AssociatedTypeProjection(Box::new(
                BamlTyAssociatedTypeProjection {
                    base: Some(Box::new(runtime_ty_to_proto_ty(&RealizedTy::int()))),
                    interface: Some(Box::new(runtime_ty_to_proto_ty(&RealizedTy::Interface(
                        TypeName::from_dotted_path("user.HasOutput"),
                        Box::new([]),
                        Box::new([]),
                    )))),
                    member: "Output".to_string(),
                },
            ))),
        };
        for (ty, refused) in [
            (&type_var, "type variable"),
            (&nested, "type variable"),
            (&projection, "associated-type projection"),
        ] {
            assert!(
                matches!(
                    proto_ty_to_runtime_ty(ty),
                    Err(crate::CtypesError::UnrealizedType { variant }) if variant == refused
                ),
                "{ty:?}"
            );
        }
    }

    #[test]
    fn roundtrip_preserves_every_literal_identity() {
        for literal in [
            Literal::String("draft".into()),
            Literal::Int(42),
            Literal::Bigint(42.into()),
            Literal::Float("1.25".into()),
            Literal::Bool(true),
        ] {
            assert_roundtrip(&RealizedTy::Literal(literal, Freshness::Regular));
        }
    }

    #[test]
    fn roundtrip_interface() {
        assert_roundtrip(&RealizedTy::Interface(
            TypeName::from_dotted_path("user.Iterator"),
            Box::new([RealizedTy::int()]),
            Box::new([(Name::new("Item"), RealizedTy::string())]),
        ));
    }

    #[test]
    fn roundtrip_function() {
        assert_roundtrip(&RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::int()),
            throws: Box::new(RealizedTy::Never),
        });
    }

    #[test]
    fn unsupported_type_fields_are_refused_not_ignored() {
        let alias = BamlTy {
            ty: Some(TyVariant::TypeAlias(
                crate::baml_bridge::cffi::BamlTyTypeAlias {
                    head: Some(crate::baml_bridge::cffi::baml_ty_type_alias::Head::Name(
                        "user.Tree".to_string(),
                    )),
                    type_args: vec![runtime_ty_to_proto_ty(&RealizedTy::int())],
                },
            )),
        };
        assert!(matches!(
            crate::ty_decode::proto_ty_to_runtime_ty(&alias),
            Err(crate::CtypesError::UnsupportedTypeField {
                field: "BamlTyTypeAlias.type_args"
            })
        ));
        let mut function = runtime_ty_to_proto_ty(&RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::int()),
            throws: Box::new(RealizedTy::Never),
        });
        let Some(TyVariant::Function(f)) = &mut function.ty else {
            panic!("a function type encodes as a function");
        };
        f.generic_params.push("T".to_string());
        assert!(matches!(
            crate::ty_decode::proto_ty_to_runtime_ty(&function),
            Err(crate::CtypesError::UnsupportedTypeField {
                field: "BamlTyFunction.generic_params"
            })
        ));
    }

    #[test]
    fn decode_sorts_interface_bindings() {
        let unsorted = BamlTy {
            ty: Some(TyVariant::Interface(BamlTyInterface {
                head: Some(crate::baml_bridge::cffi::baml_ty_interface::Head::Name(
                    "user.I".to_string(),
                )),
                type_args: vec![],
                bindings: vec![
                    BamlTyAssociatedBinding {
                        name: "Z".to_string(),
                        ty: Some(runtime_ty_to_proto_ty(&RealizedTy::int())),
                    },
                    BamlTyAssociatedBinding {
                        name: "A".to_string(),
                        ty: Some(runtime_ty_to_proto_ty(&RealizedTy::string())),
                    },
                ],
            })),
        };
        let RealizedTy::Interface(_, _, bindings) =
            proto_ty_to_runtime_ty(&unsorted).expect("decode")
        else {
            panic!("expected interface");
        };
        let names: Vec<&str> = bindings.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["A", "Z"], "decode must sort bindings by name");
    }
}
