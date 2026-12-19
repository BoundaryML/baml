use crate::sap_model::{
    ArrayTy, ClassTy, EnumTy, EnumVariantTy, MapTy, NamedTy, ParseTy, ShapedTy, StreamStateTy,
    TupleTy, Ty, TyResolvedRef, UnionTy,
};

pub trait ToBamlTy {
    fn to_baml_ty(&self) -> ParseTy;
}

impl ToBamlTy for TyResolvedRef<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        match self {
            TyResolvedRef::Int(_) => ParseTy::Int,
            TyResolvedRef::Bigint(_) => ParseTy::Bigint,
            TyResolvedRef::Float(_) => ParseTy::Float,
            TyResolvedRef::String(_) => ParseTy::String,
            TyResolvedRef::Bool(_) => ParseTy::Bool,
            TyResolvedRef::Null(_) => ParseTy::Null,
            TyResolvedRef::Media(_) => ParseTy::Never,
            TyResolvedRef::LiteralInt(v) => {
                ParseTy::Literal(baml_type::Literal::Int(v.0), baml_type::Freshness::Regular)
            }
            TyResolvedRef::LiteralBigint(v) => ParseTy::Literal(
                baml_type::Literal::Bigint(v.0.clone()),
                baml_type::Freshness::Regular,
            ),
            TyResolvedRef::LiteralString(v) => ParseTy::Literal(
                baml_type::Literal::String(v.0.to_string()),
                baml_type::Freshness::Regular,
            ),
            TyResolvedRef::LiteralBool(v) => {
                ParseTy::Literal(baml_type::Literal::Bool(v.0), baml_type::Freshness::Regular)
            }
            TyResolvedRef::Array(a) => a.to_baml_ty(),
            TyResolvedRef::Tuple(t) => t.to_baml_ty(),
            TyResolvedRef::Map(m) => m.to_baml_ty(),
            TyResolvedRef::Class(c) => c.to_baml_ty(),
            TyResolvedRef::Enum(e) => e.to_baml_ty(),
            TyResolvedRef::EnumVariant(ev) => ev.to_baml_ty(),
            TyResolvedRef::Union(u) => u.to_baml_ty(),
            TyResolvedRef::StreamState(s) => s.to_baml_ty(),
            TyResolvedRef::Shaped(s) => s.to_baml_ty(),
        }
    }
}

impl ToBamlTy for Ty<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        match self {
            Ty::Resolved(resolved) => resolved.as_ref().to_baml_ty(),
            Ty::ResolvedRef(resolved_ref) => resolved_ref.to_baml_ty(),
            Ty::Unresolved(name) => name.to_ty(),
        }
    }
}

impl ToBamlTy for ArrayTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        ParseTy::List(Box::new(self.ty.to_baml_ty()))
    }
}

impl ToBamlTy for TupleTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        ParseTy::Tuple(self.items.iter().map(ToBamlTy::to_baml_ty).collect())
    }
}

impl ToBamlTy for MapTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        ParseTy::Map {
            key: Box::new(self.key.to_baml_ty()),
            value: Box::new(self.value.to_baml_ty()),
        }
    }
}

impl ToBamlTy for ClassTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        self.name.to_ty()
    }
}

impl ToBamlTy for EnumTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        self.name.to_ty()
    }
}

impl ToBamlTy for ShapedTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        self.name.to_ty()
    }
}

impl ToBamlTy for EnumVariantTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        ParseTy::EnumVariant(
            self.name
                .decl()
                .unwrap_or_else(|| unreachable!("an enum variant's enum is named"))
                .clone(),
            baml_type::Name::new(self.value.name.as_ref()),
        )
    }
}

impl ToBamlTy for UnionTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        ParseTy::Union(self.variants.iter().map(ToBamlTy::to_baml_ty).collect())
    }
}

impl ToBamlTy for StreamStateTy<'_, NamedTy> {
    fn to_baml_ty(&self) -> ParseTy {
        self.value.to_baml_ty()
    }
}
