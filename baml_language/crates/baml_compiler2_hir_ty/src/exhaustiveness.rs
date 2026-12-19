use std::fmt;

use baml_base::Literal;
use baml_type::{DeclName, PrimitiveType, Ty, contains_error};
use rustc_hash::FxHashSet;

use crate::render::{Spell, Viewpoint};

#[derive(Debug, Clone)]
pub enum Ctor {
    Type(Ty),
    Slice(SliceShape),
    Class(DeclName, Box<[Ty]>),
    Interface(Ty),
    Tuple(usize),

    UnionMember(Ty),

    Or,

    Wildcard,
    NonExhaustive,
    Missing,
}

fn class_args_identity_eq(a: &[Ty], b: &[Ty]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| ty_ctor_identity(x) == ty_ctor_identity(y))
}

impl PartialEq for Ctor {
    fn eq(&self, other: &Self) -> bool {
        use Ctor::{
            Class, Interface, Missing, NonExhaustive, Or, Slice, Tuple, Type, UnionMember, Wildcard,
        };
        match (self, other) {
            (Type(a), Type(b)) => ty_ctor_identity(a) == ty_ctor_identity(b),
            (Slice(a), Slice(b)) => a == b,
            (Tuple(a), Tuple(b)) => a == b,
            (Class(a, aa), Class(b, ba)) => a == b && class_args_identity_eq(aa, ba),
            (Interface(a), Interface(b)) => ty_ctor_identity(a) == ty_ctor_identity(b),
            (UnionMember(a), UnionMember(b)) => ty_ctor_identity(a) == ty_ctor_identity(b),
            (Or, Or)
            | (Wildcard, Wildcard)
            | (NonExhaustive, NonExhaustive)
            | (Missing, Missing) => true,
            _ => false,
        }
    }
}
impl Eq for Ctor {}

impl std::hash::Hash for Ctor {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        use Ctor::{
            Class, Interface, Missing, NonExhaustive, Or, Slice, Tuple, Type, UnionMember, Wildcard,
        };
        std::mem::discriminant(self).hash(state);
        match self {
            Type(ty) => ty_ctor_identity(ty).hash(state),
            Slice(s) => s.hash(state),
            Tuple(n) => n.hash(state),
            Class(qtn, args) => {
                qtn.hash(state);
                for arg in args {
                    ty_ctor_identity(arg).hash(state);
                }
            }
            Interface(ty) => ty_ctor_identity(ty).hash(state),
            UnionMember(ty) => ty_ctor_identity(ty).hash(state),
            Or | Wildcard | NonExhaustive | Missing => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SliceShape {
    Fixed(usize),
    Variable { prefix: usize, suffix: usize },
}

impl SliceShape {
    pub fn arity(&self) -> usize {
        match self {
            SliceShape::Fixed(n) => *n,
            SliceShape::Variable { prefix, suffix } => prefix + suffix,
        }
    }
}

impl Ctor {
    pub fn arity(&self, ty: &Ty, cx: &dyn PatCtx) -> usize {
        match self {
            Ctor::Type(_) | Ctor::Wildcard | Ctor::NonExhaustive | Ctor::Missing | Ctor::Or => 0,
            Ctor::UnionMember(_) => 1,
            Ctor::Slice(shape) => shape.arity(),
            Ctor::Tuple(arity) => *arity,
            Ctor::Class(qtn, args) => cx
                .class_field_types(qtn, &class_ty_for_ctor(qtn, args, ty))
                .len(),
            Ctor::Interface(iface_ty) => cx.interface_field_types(iface_ty).len(),
        }
    }

    pub fn covers(&self, other: &Ctor, cx: &dyn PatCtx) -> bool {
        use Ctor::{
            Class, Interface, Missing, NonExhaustive, Or, Slice, Tuple, Type, UnionMember, Wildcard,
        };
        match (self, other) {
            (Wildcard, _) => true,
            (_, Wildcard) => false,
            (Type(a), Type(b)) => ty_ctor_identity(a) == ty_ctor_identity(b) || cx.is_subtype(b, a),
            (Tuple(a), Tuple(b)) => a == b,
            (Class(a, aa), Class(b, ba)) => a == b && !class_args_definitely_distinct(aa, ba),
            (Interface(a), Interface(b)) => ty_ctor_identity(a) == ty_ctor_identity(b),
            (Slice(a), Slice(b)) => slice_covers(a, b),
            (UnionMember(a), UnionMember(b)) => ty_ctor_identity(a) == ty_ctor_identity(b),
            (NonExhaustive, NonExhaustive) => true,
            (Missing, Missing) => true,
            (Or, Or) => true,
            _ => false,
        }
    }
}

fn class_args_definitely_distinct(a: &[Ty], b: &[Ty]) -> bool {
    a.len() == b.len()
        && !class_args_have_recovery(a)
        && !class_args_have_recovery(b)
        && a.iter()
            .zip(b.iter())
            .any(|(x, y)| ty_ctor_identity(x) != ty_ctor_identity(y))
}

fn class_args_have_recovery(args: &[Ty]) -> bool {
    args.iter().any(contains_error)
}

fn class_ty_for_ctor(qtn: &DeclName, args: &[Ty], fallback: &Ty) -> Ty {
    match fallback {
        Ty::Class(fallback_qtn, _) if fallback_qtn == qtn => fallback.clone(),
        _ => Ty::Class(qtn.clone(), args.into()),
    }
}

fn slice_covers(a: &SliceShape, b: &SliceShape) -> bool {
    use SliceShape::{Fixed, Variable};
    match (a, b) {
        (Fixed(n), Fixed(m)) => n == m,
        (
            Variable {
                prefix: ap,
                suffix: as_,
            },
            Fixed(m),
        ) => *ap + *as_ <= *m,
        (
            Variable {
                prefix: ap,
                suffix: as_,
            },
            Variable {
                prefix: bp,
                suffix: bs,
            },
        ) => ap + as_ <= bp + bs && (ap <= bp && as_ <= bs),
        (Fixed(_), Variable { .. }) => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CtorIdentity(String);

pub fn ty_ctor_identity<N: baml_type::Head + CtorHead>(ty: &Ty<N>) -> CtorIdentity {
    let mut s = String::new();
    write_ty_identity(&mut s, ty);
    CtorIdentity(s)
}

pub trait CtorHead {
    fn ctor_identity(&self) -> String;
}

impl CtorHead for DeclName {
    fn ctor_identity(&self) -> String {
        let mut out = format!("{:?}", self.root());
        for segment in self.namespace() {
            out.push('.');
            out.push_str(segment.as_str());
        }
        out.push('.');
        out.push_str(self.name().as_str());
        out
    }
}

impl CtorHead for baml_type::TypeName {
    fn ctor_identity(&self) -> String {
        self.render_dotted(false)
    }
}

fn write_ty_identity<N: baml_type::Head + CtorHead>(out: &mut String, ty: &Ty<N>) {
    use std::fmt::Write;
    match ty {
        Ty::Literal(lit, _) => {
            out.push_str("L:");
            write_literal_identity(out, lit);
        }
        Ty::EnumVariant(qtn, name) => {
            let _ = write!(out, "EV:{}::{name}", qtn.ctor_identity());
        }
        Ty::Enum(qtn) => {
            let _ = write!(out, "E:{}", qtn.ctor_identity());
        }
        Ty::Class(qtn, args) => {
            let _ = write!(out, "C:{}<", qtn.ctor_identity());
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_ty_identity(out, a);
            }
            out.push('>');
        }
        Ty::Interface(qtn, args, associated_bindings) => {
            let _ = write!(out, "I:{}<", qtn.ctor_identity());
            let mut wrote_any = false;
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_ty_identity(out, a);
                wrote_any = true;
            }
            for (name, ty) in associated_bindings {
                if wrote_any {
                    out.push(',');
                }
                let _ = write!(out, "{name}=");
                write_ty_identity(out, ty);
                wrote_any = true;
            }
            out.push('>');
        }
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } => {
            out.push_str("Assoc<");
            write_ty_identity(out, base);
            out.push_str(" as ");
            write_ty_identity(out, &interface.to_ty());
            let _ = write!(out, ".{member}>");
        }
        Ty::Int => out.push_str("P:Int"),
        Ty::Bigint => out.push_str("P:Bigint"),
        Ty::Float => out.push_str("P:Float"),
        Ty::String => out.push_str("P:String"),
        Ty::Bool => out.push_str("P:Bool"),
        Ty::Null => out.push_str("P:Null"),
        Ty::Uint8Array => out.push_str("P:Uint8Array"),
        Ty::Tuple(elements) => {
            out.push_str("T:(");
            for (i, e) in elements.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_ty_identity(out, e);
            }
            out.push(')');
        }
        Ty::Union(members) => {
            out.push_str("U:[");
            for (i, m) in members.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                write_ty_identity(out, m);
            }
            out.push(']');
        }
        Ty::List(elem) => {
            out.push_str("Lst:");
            write_ty_identity(out, elem);
        }
        Ty::Map {
            key: k, value: v, ..
        } => {
            out.push_str("M:");
            write_ty_identity(out, k);
            out.push(',');
            write_ty_identity(out, v);
        }
        Ty::TypeAlias(qtn) => {
            let _ = write!(out, "A:{}", qtn.ctor_identity());
        }
        Ty::GenericTypeAlias(qtn, args) => {
            let _ = write!(out, "A:{}", qtn.ctor_identity());
            if !args.is_empty() {
                out.push('<');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_ty_identity(out, arg);
                }
                out.push('>');
            }
        }
        Ty::TypeVar(name) => {
            let _ = write!(out, "V:{name}");
        }
        Ty::Never => out.push_str("Never"),
        Ty::Unknown => out.push_str("BUnk"),
        Ty::Error => out.push_str("Err"),
        Ty::Type => out.push_str("Type"),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            out.push_str("Fn(");
            for (i, param) in params.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_ty_identity(out, &param.ty);
            }
            out.push_str(")->");
            write_ty_identity(out, ret);
            out.push('!');
            write_ty_identity(out, throws);
        }
        Ty::Future(value, error) => {
            out.push_str("Fut<");
            write_ty_identity(out, value);
            out.push(',');
            write_ty_identity(out, error);
            out.push('>');
        }
        Ty::Resource => out.push_str("Res"),
        Ty::PromptAst => out.push_str("PAst"),
    }
}

fn write_literal_identity(out: &mut String, lit: &Literal) {
    use std::fmt::Write;
    match lit {
        Literal::Int(v) => {
            let _ = write!(out, "i{v}");
        }
        Literal::Bigint(v) => {
            let _ = write!(out, "i{v}n");
        }
        Literal::Bool(v) => {
            out.push_str(if *v { "bT" } else { "bF" });
        }
        Literal::String(v) => {
            let _ = write!(out, "s{v:?}");
        }
        Literal::Float(s) => {
            let canon = match s.parse::<f64>() {
                Ok(f) if f.is_nan() => "nan".to_string(),
                Ok(0.0) => "0".to_string(),
                Ok(f) => format!("{:x}", f.to_bits()),
                Err(_) => format!("raw:{s}"),
            };
            let _ = write!(out, "f{canon}");
        }
    }
}

#[derive(Debug, Clone)]
pub struct DPat {
    pub ctor: Ctor,
    pub fields: Vec<DPat>,
    pub arity: usize,
    pub ty: Ty,
}

impl DPat {
    pub fn wildcard(ty: Ty) -> Self {
        Self {
            ctor: Ctor::Wildcard,
            fields: vec![],
            arity: 0,
            ty,
        }
    }
    pub fn type_test(ty: Ty, scrutinee_ty: Ty) -> Self {
        Self {
            ctor: Ctor::Type(ty),
            fields: vec![],
            arity: 0,
            ty: scrutinee_ty,
        }
    }
    pub fn class(qtn: DeclName, fields: Vec<DPat>, ty: Ty) -> Self {
        Self {
            ctor: Ctor::Class(qtn, Box::new([])),
            arity: fields.len(),
            fields,
            ty,
        }
    }
    pub fn class_inst(qtn: DeclName, args: Box<[Ty]>, fields: Vec<DPat>, ty: Ty) -> Self {
        Self {
            ctor: Ctor::Class(qtn, args),
            arity: fields.len(),
            fields,
            ty,
        }
    }
    pub fn interface(iface_ty: Ty, fields: Vec<DPat>, ty: Ty) -> Self {
        Self {
            ctor: Ctor::Interface(iface_ty),
            arity: fields.len(),
            fields,
            ty,
        }
    }
    pub fn tuple(fields: Vec<DPat>, ty: Ty) -> Self {
        Self {
            ctor: Ctor::Tuple(fields.len()),
            arity: fields.len(),
            fields,
            ty,
        }
    }
    pub fn slice(shape: SliceShape, fields: Vec<DPat>, ty: Ty) -> Self {
        debug_assert_eq!(shape.arity(), fields.len());
        Self {
            ctor: Ctor::Slice(shape),
            arity: fields.len(),
            fields,
            ty,
        }
    }
    pub fn or(alts: Vec<DPat>, ty: Ty) -> Self {
        debug_assert!(alts.len() >= 2, "Or pattern needs ≥2 alternatives");
        Self {
            ctor: Ctor::Or,
            arity: alts.len(),
            fields: alts,
            ty,
        }
    }
    pub fn union_member(member_ty: Ty, inner: DPat, scrut_ty: Ty) -> Self {
        Self {
            ctor: Ctor::UnionMember(member_ty),
            arity: 1,
            fields: vec![inner],
            ty: scrut_ty,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WitnessPat {
    pub ctor: Ctor,
    pub fields: Vec<WitnessPat>,
    pub ty: Ty,
}

impl WitnessPat {
    pub fn wildcard(ty: Ty) -> Self {
        Self {
            ctor: Ctor::Wildcard,
            fields: vec![],
            ty,
        }
    }
    pub fn new(ctor: Ctor, fields: Vec<WitnessPat>, ty: Ty) -> Self {
        Self { ctor, fields, ty }
    }
}

pub fn render_witness_pat(
    db: &dyn baml_compiler2_hir::Db,
    vp: &Viewpoint<'_>,
    w: &WitnessPat,
) -> String {
    w.render_with(
        vp,
        Some(
            &|qtn: &DeclName| match crate::facts::definition_of(db, qtn) {
                Some(baml_compiler2_hir::contributions::Definition::Class(class_loc)) => {
                    baml_compiler2_hir::item_data::class_data(db, class_loc)
                        .fields
                        .iter()
                        .map(|f| f.name.clone())
                        .collect()
                }
                _ => crate::extern_loc::mounted_class_loc(db, qtn)
                    .map(|class| {
                        crate::extern_loc::extern_class_row(db, class)
                            .body
                            .fields()
                            .iter()
                            .map(|(name, ..)| name.clone())
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        ),
    )
}

pub(crate) fn class_witness_head(vp: &Viewpoint<'_>, qtn: &DeclName, args: &[Ty]) -> String {
    let name = qtn.spell(vp);
    if args.is_empty() {
        return name;
    }
    let args = args
        .iter()
        .map(|ty| ty.spell(vp))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{name}<{args}>")
}

type FieldNames<'a> = Option<&'a dyn Fn(&DeclName) -> Vec<baml_type::Name>>;

impl WitnessPat {
    pub fn render(&self, vp: &Viewpoint<'_>) -> String {
        self.render_with(vp, None)
    }

    fn render_with(&self, vp: &Viewpoint<'_>, field_names: FieldNames<'_>) -> String {
        use std::fmt::Write as _;

        let mut out = String::new();
        let f = &mut out;
        let written: fmt::Result = (|| -> fmt::Result {
            match &self.ctor {
                Ctor::Wildcard | Ctor::NonExhaustive | Ctor::Missing => write!(f, "_"),
                Ctor::Or => write!(f, "_"),
                Ctor::UnionMember(member_ty) => match self.fields.first() {
                    Some(inner)
                        if !matches!(
                            inner.ctor,
                            Ctor::Wildcard | Ctor::NonExhaustive | Ctor::Missing
                        ) =>
                    {
                        write!(f, "{}", inner.render_with(vp, field_names))
                    }
                    _ => write_member_ty_witness(f, vp, member_ty),
                },
                Ctor::Type(ty) => write_type_witness(f, vp, ty),
                Ctor::Class(qtn, args) => {
                    let names = field_names.map(|names| names(qtn)).unwrap_or_default();
                    let fields = self.fields.iter().enumerate().map(|(i, fld)| {
                        let rendered = fld.render_with(vp, field_names);
                        match names.get(i) {
                            Some(name) => format!("{name}: {rendered}"),
                            None => rendered,
                        }
                    });
                    write_struct(f, &class_witness_head(vp, qtn, args), fields)
                }
                Ctor::Interface(ty) => write_struct(
                    f,
                    &ty.spell(vp),
                    self.fields.iter().map(|fld| fld.render(vp)),
                ),
                Ctor::Tuple(_) => {
                    let fields: Vec<String> = self
                        .fields
                        .iter()
                        .map(|fld| fld.render_with(vp, field_names))
                        .collect();
                    write!(f, "{}", baml_type::render_tuple(&fields))
                }
                Ctor::Slice(shape) => {
                    write!(f, "[")?;
                    match shape {
                        SliceShape::Fixed(_) => {
                            for (i, fld) in self.fields.iter().enumerate() {
                                if i > 0 {
                                    write!(f, ", ")?;
                                }
                                write!(f, "{}", fld.render(vp))?;
                            }
                        }
                        SliceShape::Variable { prefix, suffix: _ } => {
                            for (i, fld) in self.fields.iter().enumerate() {
                                if i > 0 {
                                    write!(f, ", ")?;
                                }
                                if i == *prefix {
                                    write!(f, "..")?;
                                    if !self.fields[i..].is_empty() {
                                        write!(f, ", ")?;
                                    }
                                }
                                write!(f, "{}", fld.render(vp))?;
                            }
                            if self.fields.len() == *prefix {
                                if !self.fields.is_empty() {
                                    write!(f, ", ")?;
                                }
                                write!(f, "..")?;
                            }
                        }
                    }
                    write!(f, "]")
                }
            }
        })();
        written.unwrap_or_else(|never| unreachable!("writing to a String cannot fail: {never}"));
        out
    }
}

fn write_struct(f: &mut String, head: &str, fields: impl Iterator<Item = String>) -> fmt::Result {
    use std::fmt::Write as _;

    let fields: Vec<String> = fields.collect();
    if fields.is_empty() {
        write!(f, "{head} {{}}")
    } else {
        write!(f, "{head} {{ {} }}", fields.join(", "))
    }
}

fn write_type_witness(f: &mut String, vp: &Viewpoint<'_>, ty: &Ty) -> fmt::Result {
    use std::fmt::Write as _;

    match ty {
        Ty::Literal(lit, _) => match lit {
            Literal::Int(v) => write!(f, "{v}"),
            Literal::Bigint(v) => write!(f, "{v}n"),
            Literal::Bool(v) => write!(f, "{v}"),
            Literal::String(v) => write!(f, "{v:?}"),
            Literal::Float(s) => write!(f, "{s}"),
        },
        Ty::EnumVariant(qtn, variant) => write!(f, "{}.{variant}", qtn.spell(vp)),
        Ty::Null => write!(f, "null"),
        _ => write!(f, "{ty:?}"),
    }
}

fn write_member_ty_witness(f: &mut String, vp: &Viewpoint<'_>, ty: &Ty) -> fmt::Result {
    use std::fmt::Write as _;

    match ty {
        Ty::Int => write!(f, "{}", PrimitiveType::Int),
        Ty::Bigint => write!(f, "{}", PrimitiveType::Bigint),
        Ty::Float => write!(f, "{}", PrimitiveType::Float),
        Ty::String => write!(f, "{}", PrimitiveType::String),
        Ty::Bool => write!(f, "{}", PrimitiveType::Bool),
        Ty::Null => write!(f, "{}", PrimitiveType::Null),
        Ty::Uint8Array => write!(f, "{}", PrimitiveType::Uint8Array),
        Ty::Interface(_, _, _) => write!(f, "{}", ty.spell(vp)),
        Ty::Class(qtn, _) | Ty::Enum(qtn) => write!(f, "{}", qtn.spell(vp)),
        Ty::EnumVariant(qtn, variant) => write!(f, "{}.{variant}", qtn.spell(vp)),
        Ty::Literal(_, _) => write_type_witness(f, vp, ty),
        _ => write!(f, "_"),
    }
}

pub trait PatCtx {
    fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor>;

    fn class_field_types(&self, qtn: &DeclName, ty: &Ty) -> Vec<Ty>;

    fn interface_field_types(&self, _ty: &Ty) -> Vec<Ty> {
        Vec::new()
    }

    fn interface_field_projection_for_class(
        &self,
        _iface_ty: &Ty,
        _class_qtn: &DeclName,
        _class_type_args: &[Ty],
    ) -> Option<Vec<usize>> {
        None
    }

    fn interface_ctor_covers_column(&self, iface_ty: &Ty, col_ty: &Ty) -> bool {
        ty_ctor_identity(iface_ty) == ty_ctor_identity(col_ty)
    }

    fn slice_field_types(&self, shape: &SliceShape, ty: &Ty) -> Vec<Ty> {
        let elem = self.list_element_type(ty);
        vec![elem; shape.arity()]
    }

    fn is_subtype(&self, _sub: &Ty, _sup: &Ty) -> bool {
        false
    }

    fn list_element_type(&self, ty: &Ty) -> Ty;

    fn is_inhabited(&self, ty: &Ty) -> bool {
        is_inhabited_default(ty, self, &mut FxHashSet::default())
    }
}

fn is_inhabited_default<C: PatCtx + ?Sized>(
    ty: &Ty,
    cx: &C,
    seen: &mut FxHashSet<DeclName>,
) -> bool {
    match ty {
        Ty::Never => false,
        Ty::Class(qtn, _) => {
            if !seen.insert(qtn.clone()) {
                return true;
            }
            let r = cx
                .class_field_types(qtn, ty)
                .iter()
                .all(|f| is_inhabited_default(f, cx, seen));
            seen.remove(qtn);
            r
        }
        Ty::Union(members) => members.iter().any(|m| is_inhabited_default(m, cx, seen)),
        Ty::Tuple(elements) => elements.iter().all(|e| is_inhabited_default(e, cx, seen)),
        Ty::List(_) => true,
        _ => true,
    }
}

#[derive(Debug, Clone)]
struct Row<'p> {
    pats: Vec<&'p DPat>,
    arm: ArmId,
    useful: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArmId(pub usize);

#[derive(Debug, Clone)]
struct Matrix<'p> {
    rows: Vec<Row<'p>>,
    col_tys: Vec<Ty>,
}

impl<'p> Matrix<'p> {
    fn new(arms: &'p [DPat], scrut_ty: Ty) -> Self {
        let rows = arms
            .iter()
            .enumerate()
            .map(|(i, p)| Row {
                pats: vec![p],
                arm: ArmId(i),
                useful: false,
            })
            .collect();
        Self {
            rows,
            col_tys: vec![scrut_ty],
        }
    }

    fn col_count(&self) -> usize {
        self.col_tys.len()
    }
    fn first_col_ty(&self) -> &Ty {
        &self.col_tys[0]
    }

    fn specialize<'a>(
        &self,
        cx: &dyn PatCtx,
        ctor: &Ctor,
        sub_tys: &[Ty],
        wild_pad: &'a [DPat],
    ) -> Matrix<'a>
    where
        'p: 'a,
    {
        if matches!(ctor, Ctor::Or) {
            let mut new_rows = Vec::new();
            for row in &self.rows {
                let head = row.pats[0];
                let tail = &row.pats[1..];
                match &head.ctor {
                    Ctor::Or => {
                        for alt in &head.fields {
                            let mut pats: Vec<&DPat> = vec![alt];
                            pats.extend_from_slice(tail);
                            new_rows.push(Row {
                                pats,
                                arm: row.arm,
                                useful: row.useful,
                            });
                        }
                    }
                    _ => {
                        new_rows.push(Row {
                            pats: row.pats.clone(),
                            arm: row.arm,
                            useful: row.useful,
                        });
                    }
                }
            }
            return Matrix {
                rows: new_rows,
                col_tys: self.col_tys.clone(),
            };
        }

        let arity = sub_tys.len();
        let mut new_rows = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let head = row.pats[0];
            let tail = &row.pats[1..];
            match &head.ctor {
                Ctor::Wildcard => {
                    let mut pats: Vec<&DPat> = (0..arity).map(|i| &wild_pad[i]).collect();
                    pats.extend_from_slice(tail);
                    new_rows.push(Row {
                        pats,
                        arm: row.arm,
                        useful: row.useful,
                    });
                }
                _ => {
                    let interface_projection = match (&head.ctor, ctor) {
                        (Ctor::Interface(iface_ty), Ctor::Class(class_qtn, class_args)) => {
                            cx.interface_field_projection_for_class(iface_ty, class_qtn, class_args)
                        }
                        _ => None,
                    };
                    if !head.ctor.covers(ctor, cx) && interface_projection.is_none() {
                        continue;
                    }

                    let mut pats: Vec<&DPat> = (0..arity).map(|i| &wild_pad[i]).collect();
                    let head_arity = head.fields.len();
                    match interface_projection {
                        Some(projection) => {
                            for (interface_idx, class_idx) in projection.into_iter().enumerate() {
                                if let Some(fld) = head.fields.get(interface_idx)
                                    && class_idx < arity
                                {
                                    pats[class_idx] = fld;
                                }
                            }
                        }
                        None => match &head.ctor {
                            Ctor::Slice(SliceShape::Variable { prefix, suffix })
                                if head_arity != arity =>
                            {
                                for (i, fld) in head.fields.iter().enumerate() {
                                    let new_idx = if i < *prefix {
                                        i
                                    } else {
                                        debug_assert!(i >= *prefix && i < prefix + suffix);
                                        i + arity - head_arity
                                    };
                                    pats[new_idx] = fld;
                                }
                            }
                            _ => {
                                for (i, fld) in head.fields.iter().enumerate() {
                                    if i < arity {
                                        pats[i] = fld;
                                    }
                                }
                            }
                        },
                    }
                    pats.extend_from_slice(tail);
                    new_rows.push(Row {
                        pats,
                        arm: row.arm,
                        useful: row.useful,
                    });
                }
            }
        }
        let mut col_tys = sub_tys.to_vec();
        col_tys.extend_from_slice(&self.col_tys[1..]);
        Matrix {
            rows: new_rows,
            col_tys,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UsefulnessReport {
    pub missing: Vec<WitnessPat>,
    pub unreachable_arms: Vec<ArmId>,
}

pub fn compute_match_usefulness(cx: &dyn PatCtx, arms: &[DPat], scrut_ty: Ty) -> UsefulnessReport {
    if !cx.is_inhabited(&scrut_ty) {
        return UsefulnessReport {
            missing: vec![],
            unreachable_arms: (0..arms.len()).map(ArmId).collect(),
        };
    }

    let mut matrix = Matrix::new(arms, scrut_ty);
    let mut witness_matrix = WitnessMatrix::empty();
    compute_exhaustiveness(cx, &mut matrix, &mut witness_matrix);

    let used: FxHashSet<ArmId> = matrix
        .rows
        .iter()
        .filter(|r| r.useful)
        .map(|r| r.arm)
        .collect();
    let mut unreachable_arms: Vec<ArmId> = (0..arms.len())
        .map(ArmId)
        .filter(|a| !used.contains(a))
        .collect();
    unreachable_arms.sort();
    unreachable_arms.dedup();

    let missing: Vec<WitnessPat> = witness_matrix.into_single_column();

    UsefulnessReport {
        missing,
        unreachable_arms,
    }
}

#[derive(Debug, Clone)]
struct WitnessStack(Vec<WitnessPat>);

impl WitnessStack {
    fn apply_ctor(mut self, ctor: &Ctor, arity: usize, ty: &Ty) -> Self {
        let len = self.0.len();
        let fields: Vec<WitnessPat> = self.0.drain((len - arity)..).rev().collect();
        self.0
            .push(WitnessPat::new(ctor.clone(), fields, ty.clone()));
        self
    }
    fn push(&mut self, pat: WitnessPat) {
        self.0.push(pat);
    }
}

#[derive(Debug, Clone)]
struct WitnessMatrix(Vec<WitnessStack>);

impl WitnessMatrix {
    fn empty() -> Self {
        WitnessMatrix(Vec::new())
    }
    fn unit() -> Self {
        WitnessMatrix(vec![WitnessStack(Vec::new())])
    }
    fn extend(&mut self, other: WitnessMatrix) {
        self.0.extend(other.0);
    }
    fn apply_ctor(&mut self, ctor: &Ctor, arity: usize, ty: &Ty) {
        let stacks = std::mem::take(&mut self.0);
        self.0 = stacks
            .into_iter()
            .map(|s| s.apply_ctor(ctor, arity, ty))
            .collect();
    }
    fn apply_missing(&mut self, missing: &[Ctor], ty: &Ty, cx: &dyn PatCtx) {
        let original = std::mem::take(&mut self.0);
        for ctor in missing {
            let field_tys = ctor_sub_tys(cx, ctor, ty);
            if field_tys.iter().any(|t| !cx.is_inhabited(t)) {
                continue;
            }
            let fields: Vec<WitnessPat> = field_tys.into_iter().map(WitnessPat::wildcard).collect();
            let pat = WitnessPat::new(ctor.clone(), fields, ty.clone());
            for stack in &original {
                let mut new_stack = stack.clone();
                new_stack.push(pat.clone());
                self.0.push(new_stack);
            }
        }
    }
    fn into_single_column(self) -> Vec<WitnessPat> {
        self.0
            .into_iter()
            .map(|mut s| {
                debug_assert_eq!(s.0.len(), 1);
                s.0.pop().unwrap()
            })
            .collect()
    }
}

fn compute_exhaustiveness(cx: &dyn PatCtx, matrix: &mut Matrix<'_>, witnesses: &mut WitnessMatrix) {
    if matrix.col_count() == 0 {
        if matrix.rows.is_empty() {
            witnesses.extend(WitnessMatrix::unit());
        } else {
            matrix.rows[0].useful = true;
        }
        return;
    }

    let col_ty = matrix.first_col_ty().clone();
    let CtorSplit {
        split,
        missing: missing_in_matrix,
        reachability_only,
    } = split_ctors(cx, &col_ty, matrix);

    for (ctor, in_alphabet) in split
        .iter()
        .map(|c| (c, true))
        .chain(reachability_only.iter().map(|c| (c, false)))
    {
        let sub_tys = ctor_sub_tys(cx, ctor, &col_ty);
        let wild_pad: Vec<DPat> = sub_tys.iter().cloned().map(DPat::wildcard).collect();

        let mut sub_matrix = matrix.specialize(cx, ctor, &sub_tys, &wild_pad);
        let mut sub_witnesses = WitnessMatrix::empty();
        compute_exhaustiveness(cx, &mut sub_matrix, &mut sub_witnesses);

        for sub_row in &sub_matrix.rows {
            if sub_row.useful {
                for parent_row in &mut matrix.rows {
                    if parent_row.arm == sub_row.arm {
                        parent_row.useful = true;
                    }
                }
            }
        }

        if !in_alphabet {
            debug_assert!(
                !matches!(ctor, Ctor::Missing | Ctor::Or | Ctor::Wildcard),
                "synthetic ctors are never reachability-only"
            );
            continue;
        }

        if matches!(ctor, Ctor::Missing) {
            sub_witnesses.apply_missing(&missing_in_matrix, &col_ty, cx);
        } else if matches!(ctor, Ctor::Or) {
        } else {
            let arity = ctor.arity(&col_ty, cx);
            sub_witnesses.apply_ctor(ctor, arity, &col_ty);
        }
        witnesses.extend(sub_witnesses);
    }
}

struct CtorSplit {
    split: Vec<Ctor>,
    missing: Vec<Ctor>,
    reachability_only: Vec<Ctor>,
}

impl CtorSplit {
    fn alphabet(split: Vec<Ctor>, missing: Vec<Ctor>) -> Self {
        Self {
            split,
            missing,
            reachability_only: vec![],
        }
    }
}

fn split_ctors(cx: &dyn PatCtx, col_ty: &Ty, matrix: &Matrix<'_>) -> CtorSplit {
    if matrix
        .rows
        .iter()
        .any(|row| matches!(&row.pats[0].ctor, Ctor::Or))
    {
        return CtorSplit::alphabet(vec![Ctor::Or], vec![]);
    }

    if matrix.rows.is_empty() {
        if !cx.is_inhabited(col_ty) {
            return CtorSplit::alphabet(vec![], vec![]);
        }
        if matches!(col_ty, Ty::List(_)) {
            return CtorSplit::alphabet(
                vec![Ctor::Missing],
                vec![Ctor::Slice(SliceShape::Variable {
                    prefix: 0,
                    suffix: 0,
                })],
            );
        }
        let all = cx.enumerate_ctors(col_ty);
        if all.is_empty() {
            return CtorSplit::alphabet(vec![], vec![]);
        }
        let missing = if all.iter().any(|c| matches!(c, Ctor::NonExhaustive)) {
            vec![Ctor::NonExhaustive]
        } else {
            dedup_ctors(all)
        };
        return CtorSplit::alphabet(vec![Ctor::Missing], missing);
    }

    let present: Vec<Ctor> = collect_column_ctors(matrix);
    let has_wildcard = present.iter().any(|c| matches!(c, Ctor::Wildcard));
    let present_no_wild: Vec<Ctor> = present
        .into_iter()
        .filter(|c| !matches!(c, Ctor::Wildcard))
        .collect();

    if matches!(col_ty, Ty::List(_)) {
        return split_slice_ctors(&present_no_wild);
    }

    let all = cx.enumerate_ctors(col_ty);

    if all.iter().any(|c| matches!(c, Ctor::NonExhaustive)) {
        if matches!(col_ty, Ty::Interface(..))
            && present_no_wild.iter().any(|c| {
                matches!(c, Ctor::Interface(iface_ty) if cx.interface_ctor_covers_column(iface_ty, col_ty))
            })
        {
            return CtorSplit::alphabet(present_no_wild, vec![]);
        }
        let mut split: Vec<Ctor> = dedup_equivalent_type_tests(cx, present_no_wild);
        let missing = vec![Ctor::NonExhaustive];
        if has_wildcard {
            split.push(Ctor::NonExhaustive);
        } else {
            split.push(Ctor::Missing);
        }
        CtorSplit::alphabet(split, missing)
    } else if all.is_empty() {
        CtorSplit::alphabet(vec![], vec![])
    } else {
        if present_no_wild.is_empty() && has_wildcard {
            return CtorSplit::alphabet(vec![Ctor::NonExhaustive], vec![]);
        }
        let all = dedup_ctors(all);
        let missing: Vec<Ctor> = all
            .iter()
            .filter(|c| !present_no_wild.iter().any(|p| p.covers(c, cx)))
            .cloned()
            .collect();
        let all_set: FxHashSet<Ctor> = all.iter().cloned().collect();
        let reachability_only: Vec<Ctor> = present_no_wild
            .into_iter()
            .filter(|c| !all_set.contains(c))
            .collect();
        CtorSplit {
            split: all,
            missing,
            reachability_only,
        }
    }
}

fn split_slice_ctors(present: &[Ctor]) -> CtorSplit {
    let column: Vec<&SliceShape> = present
        .iter()
        .filter_map(|c| {
            if let Ctor::Slice(s) = c {
                Some(s)
            } else {
                None
            }
        })
        .collect();

    let mut min_var_arity: Option<usize> = None;
    let mut max_var_prefix: usize = 0;
    let mut max_var_suffix: usize = 0;
    let mut max_fixed_plus_one: usize = 1;
    let mut seen_fixed: FxHashSet<usize> = FxHashSet::default();
    for s in &column {
        match s {
            SliceShape::Fixed(n) => {
                max_fixed_plus_one = max_fixed_plus_one.max(*n + 1);
                seen_fixed.insert(*n);
            }
            SliceShape::Variable { prefix, suffix } => {
                max_var_prefix = max_var_prefix.max(*prefix);
                max_var_suffix = max_var_suffix.max(*suffix);
                let arity = prefix + suffix;
                min_var_arity = Some(min_var_arity.map_or(arity, |m| m.min(arity)));
            }
        }
    }

    let mut max_prefix = max_var_prefix;
    let max_suffix = max_var_suffix;
    if max_prefix + max_suffix < max_fixed_plus_one {
        max_prefix = max_fixed_plus_one.saturating_sub(max_suffix);
    }
    let max_arity = max_prefix + max_suffix;

    let mut split: Vec<Ctor> = Vec::new();
    let mut missing: Vec<Ctor> = Vec::new();

    for n in 0..max_arity {
        let seen = seen_fixed.contains(&n) || min_var_arity.is_some_and(|m| m <= n);
        let c = Ctor::Slice(SliceShape::Fixed(n));
        if seen {
            split.push(c);
        } else {
            missing.push(c);
        }
    }

    let tail = Ctor::Slice(SliceShape::Variable {
        prefix: max_prefix,
        suffix: max_suffix,
    });
    let tail_seen = min_var_arity.is_some_and(|m| m <= max_arity);
    if tail_seen {
        split.push(tail);
    } else {
        missing.push(tail);
    }

    let reachability_only: Vec<Ctor> = present
        .iter()
        .filter(|c| !matches!(c, Ctor::Slice(_)))
        .cloned()
        .collect();

    if !missing.is_empty() {
        split.push(Ctor::Missing);
    }
    CtorSplit {
        split,
        missing,
        reachability_only,
    }
}

fn collect_column_ctors(matrix: &Matrix<'_>) -> Vec<Ctor> {
    let mut seen: FxHashSet<Ctor> = FxHashSet::default();
    let mut out = Vec::new();
    let mut has_wildcard = false;
    for row in &matrix.rows {
        let head = row.pats[0];
        match &head.ctor {
            Ctor::Wildcard => has_wildcard = true,
            other => {
                if seen.insert(other.clone()) {
                    out.push(other.clone());
                }
            }
        }
    }
    if has_wildcard {
        out.push(Ctor::Wildcard);
    }
    out
}

fn dedup_ctors(ctors: Vec<Ctor>) -> Vec<Ctor> {
    let mut seen: FxHashSet<Ctor> = FxHashSet::default();
    ctors
        .into_iter()
        .filter(|c| seen.insert(c.clone()))
        .collect()
}

fn dedup_equivalent_type_tests(cx: &dyn PatCtx, ctors: Vec<Ctor>) -> Vec<Ctor> {
    let mut kept: Vec<Ctor> = Vec::with_capacity(ctors.len());
    for ctor in ctors {
        let duplicate = matches!(ctor, Ctor::Type(_))
            && kept.iter().any(|earlier| {
                matches!(earlier, Ctor::Type(_))
                    && earlier.covers(&ctor, cx)
                    && ctor.covers(earlier, cx)
            });
        if !duplicate {
            kept.push(ctor);
        }
    }
    kept
}

fn ctor_sub_tys(cx: &dyn PatCtx, ctor: &Ctor, col_ty: &Ty) -> Vec<Ty> {
    match ctor {
        Ctor::Class(qtn, args) => cx.class_field_types(qtn, &class_ty_for_ctor(qtn, args, col_ty)),
        Ctor::Interface(iface_ty) => cx.interface_field_types(iface_ty),
        Ctor::Slice(shape) => cx.slice_field_types(shape, col_ty),
        Ctor::Tuple(arity) => match col_ty {
            Ty::Tuple(elements) if elements.len() == *arity => elements.to_vec(),
            _ => vec![Ty::Unknown; *arity],
        },
        Ctor::UnionMember(member_ty) => vec![member_ty.clone()],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::items_after_statements,
        clippy::cloned_ref_to_slice_refs,
        clippy::many_single_char_names,
        clippy::redundant_clone,
        clippy::redundant_closure_for_method_calls,
        clippy::single_char_pattern,
        clippy::uninlined_format_args,
        clippy::unnested_or_patterns
    )]

    use baml_base::Name;
    use baml_type::Freshness;

    use super::*;

    struct StubCtx;

    impl PatCtx for StubCtx {
        fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor> {
            match ty {
                Ty::Bool => {
                    vec![Ctor::Type(bool_lit(true)), Ctor::Type(bool_lit(false))]
                }
                Ty::Int | Ty::Float | Ty::String => vec![Ctor::NonExhaustive],
                Ty::Null => vec![Ctor::Type(ty.clone())],
                Ty::Union(members) => members
                    .iter()
                    .flat_map(|m| self.enumerate_ctors(m))
                    .collect(),
                Ty::Literal(_, _) | Ty::EnumVariant(_, _) => vec![Ctor::Type(ty.clone())],
                Ty::Never => vec![],
                Ty::TypeVar(_) => vec![Ctor::NonExhaustive],
                _ => vec![Ctor::NonExhaustive],
            }
        }

        fn class_field_types(&self, _qtn: &DeclName, _ty: &Ty) -> Vec<Ty> {
            vec![]
        }

        fn list_element_type(&self, ty: &Ty) -> Ty {
            match ty {
                Ty::List(elem) => (**elem).clone(),
                _ => ty.clone(),
            }
        }
    }

    fn bool_lit(v: bool) -> Ty {
        Ty::Literal(Literal::Bool(v), Freshness::Regular)
    }
    fn int_lit(v: i64) -> Ty {
        Ty::Literal(Literal::Int(v), Freshness::Regular)
    }
    fn float_lit(s: &str) -> Ty {
        Ty::Literal(Literal::Float(s.into()), Freshness::Regular)
    }
    fn bool_ty() -> Ty {
        Ty::Bool
    }
    fn int_ty() -> Ty {
        Ty::Int
    }

    #[test]
    fn open_tuple_shapes_compare_slot_patterns_without_consuming_other_values() {
        let shape = |first| {
            DPat::tuple(
                vec![
                    DPat::type_test(first, Ty::Unknown),
                    DPat::wildcard(Ty::Unknown),
                ],
                Ty::Unknown,
            )
        };
        let arms = vec![
            shape(bool_lit(true)),
            shape(bool_lit(true)),
            shape(bool_lit(false)),
        ];
        let report = compute_match_usefulness(&StubCtx, &arms, Ty::Unknown);
        assert_eq!(report.unreachable_arms, vec![ArmId(1)]);
        assert!(!report.missing.is_empty(), "non-tuples still need coverage");

        let mut arms = arms;
        arms.push(DPat::wildcard(Ty::Unknown));
        let report = compute_match_usefulness(&StubCtx, &arms, Ty::Unknown);
        assert_eq!(report.unreachable_arms, vec![ArmId(1)]);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn bool_exhaustive_with_both_arms() {
        let arms = vec![
            DPat::type_test(bool_lit(true), bool_ty()),
            DPat::type_test(bool_lit(false), bool_ty()),
        ];
        let report = compute_match_usefulness(&StubCtx, &arms, bool_ty());
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report.missing
        );
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn bool_non_exhaustive_missing_false() {
        let arms = vec![DPat::type_test(bool_lit(true), bool_ty())];
        let report = compute_match_usefulness(&StubCtx, &arms, bool_ty());
        assert_eq!(report.missing.len(), 1);
        assert!(matches!(report.missing[0].ctor, Ctor::Type(_)));
    }

    #[test]
    fn bool_wildcard_makes_exhaustive() {
        let arms = vec![
            DPat::type_test(bool_lit(true), bool_ty()),
            DPat::wildcard(bool_ty()),
        ];
        let report = compute_match_usefulness(&StubCtx, &arms, bool_ty());
        assert!(report.missing.is_empty());
    }

    #[test]
    fn int_requires_wildcard() {
        let arms = vec![DPat::type_test(int_lit(1), int_ty())];
        let report = compute_match_usefulness(&StubCtx, &arms, int_ty());
        assert_eq!(report.missing.len(), 1);
    }

    #[test]
    fn int_with_wildcard_is_exhaustive() {
        let arms = vec![
            DPat::type_test(int_lit(1), int_ty()),
            DPat::wildcard(int_ty()),
        ];
        let report = compute_match_usefulness(&StubCtx, &arms, int_ty());
        assert!(report.missing.is_empty());
    }

    #[test]
    fn unreachable_after_wildcard() {
        let arms = vec![
            DPat::wildcard(bool_ty()),
            DPat::type_test(bool_lit(true), bool_ty()),
        ];
        let report = compute_match_usefulness(&StubCtx, &arms, bool_ty());
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.contains(&ArmId(1)),
            "second arm should be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn typevar_requires_wildcard() {
        let tv = Ty::type_var("T");
        let arms = vec![DPat::wildcard(tv.clone())];
        let report = compute_match_usefulness(&StubCtx, &arms, tv);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn never_is_vacuously_exhaustive() {
        let never = Ty::Never;
        let arms: Vec<DPat> = vec![];
        let report = compute_match_usefulness(&StubCtx, &arms, never);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn float_canonicalization() {
        let a = ty_ctor_identity(&float_lit("1.0"));
        let b = ty_ctor_identity(&float_lit("1.00"));
        let c = ty_ctor_identity(&float_lit("1e0"));
        assert_eq!(a, b);
        assert_eq!(a, c);
    }

    #[test]
    fn array_pair_missing_diagonal() {
        let array_bool = Ty::List(Box::new(bool_ty()));

        let arm1 = DPat::slice(
            SliceShape::Fixed(2),
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::wildcard(bool_ty()),
            ],
            array_bool.clone(),
        );
        let arm2 = DPat::slice(
            SliceShape::Fixed(2),
            vec![
                DPat::type_test(bool_lit(false), bool_ty()),
                DPat::type_test(bool_lit(true), bool_ty()),
            ],
            array_bool.clone(),
        );

        struct ArrayCtx;
        impl PatCtx for ArrayCtx {
            fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor> {
                match ty {
                    Ty::Bool => vec![
                        Ctor::Type(Ty::Literal(Literal::Bool(true), Freshness::Regular)),
                        Ctor::Type(Ty::Literal(Literal::Bool(false), Freshness::Regular)),
                    ],
                    Ty::List(_) => {
                        let mut out = Vec::new();
                        for n in 0..=3 {
                            out.push(Ctor::Slice(SliceShape::Fixed(n)));
                        }
                        out.push(Ctor::Slice(SliceShape::Variable {
                            prefix: 0,
                            suffix: 0,
                        }));
                        out
                    }
                    Ty::Literal(_, _) => vec![Ctor::Type(ty.clone())],
                    _ => vec![Ctor::NonExhaustive],
                }
            }
            fn class_field_types(&self, _q: &DeclName, _t: &Ty) -> Vec<Ty> {
                vec![]
            }
            fn list_element_type(&self, ty: &Ty) -> Ty {
                match ty {
                    Ty::List(e) => (**e).clone(),
                    _ => ty.clone(),
                }
            }
        }

        let report = compute_match_usefulness(&ArrayCtx, &[arm1, arm2], array_bool);
        let missing_strings: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            missing_strings.iter().any(|s| s.contains("false, false")),
            "expected `[false, false]` in missing, got {:?}",
            missing_strings
        );
    }

    #[test]
    fn array_rest_covers_all_lengths() {
        let array_bool = Ty::List(Box::new(bool_ty()));

        let arms = vec![
            DPat::slice(SliceShape::Fixed(0), vec![], array_bool.clone()),
            DPat::slice(
                SliceShape::Fixed(1),
                vec![DPat::wildcard(bool_ty())],
                array_bool.clone(),
            ),
            DPat::slice(
                SliceShape::Variable {
                    prefix: 2,
                    suffix: 0,
                },
                vec![DPat::wildcard(bool_ty()), DPat::wildcard(bool_ty())],
                array_bool.clone(),
            ),
        ];

        struct ArrayCtx;
        impl PatCtx for ArrayCtx {
            fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor> {
                match ty {
                    Ty::Bool => vec![
                        Ctor::Type(Ty::Literal(Literal::Bool(true), Freshness::Regular)),
                        Ctor::Type(Ty::Literal(Literal::Bool(false), Freshness::Regular)),
                    ],
                    Ty::List(_) => {
                        vec![
                            Ctor::Slice(SliceShape::Fixed(0)),
                            Ctor::Slice(SliceShape::Fixed(1)),
                            Ctor::Slice(SliceShape::Variable {
                                prefix: 2,
                                suffix: 0,
                            }),
                        ]
                    }
                    Ty::Literal(_, _) => vec![Ctor::Type(ty.clone())],
                    _ => vec![Ctor::NonExhaustive],
                }
            }
            fn class_field_types(&self, _q: &DeclName, _t: &Ty) -> Vec<Ty> {
                vec![]
            }
            fn list_element_type(&self, ty: &Ty) -> Ty {
                match ty {
                    Ty::List(e) => (**e).clone(),
                    _ => ty.clone(),
                }
            }
        }

        let report = compute_match_usefulness(&ArrayCtx, &arms, array_bool);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive, got missing {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    struct TestingCtx {
        classes: std::collections::HashMap<DeclName, Vec<Ty>>,
        aliases: std::collections::HashMap<DeclName, Ty>,
    }
    impl TestingCtx {
        fn new() -> Self {
            Self {
                classes: std::collections::HashMap::new(),
                aliases: std::collections::HashMap::new(),
            }
        }
        fn register(&mut self, qtn: DeclName, fields: Vec<Ty>) {
            self.classes.insert(qtn, fields);
        }
        fn register_alias(&mut self, qtn: DeclName, target: Ty) {
            self.aliases.insert(qtn, target);
        }
        fn expand_alias(&self, ty: &Ty) -> Ty {
            let mut current = ty.clone();
            let mut seen: std::collections::HashSet<DeclName> = std::collections::HashSet::new();
            while let Ty::TypeAlias(qtn) = &current {
                if !seen.insert(qtn.clone()) {
                    return current;
                }
                match self.aliases.get(qtn) {
                    Some(target) => current = target.clone(),
                    None => return current,
                }
            }
            current
        }
    }
    impl PatCtx for TestingCtx {
        fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor> {
            let ty = self.expand_alias(ty);
            match &ty {
                Ty::Bool => {
                    vec![Ctor::Type(bool_lit(true)), Ctor::Type(bool_lit(false))]
                }
                Ty::Int | Ty::Float | Ty::String => vec![Ctor::NonExhaustive],
                Ty::Null => vec![Ctor::Type(ty.clone())],
                Ty::Union(members) => members
                    .iter()
                    .flat_map(|m| self.enumerate_ctors(m))
                    .collect(),
                Ty::Literal(_, _) | Ty::EnumVariant(_, _) => {
                    vec![Ctor::Type(ty.clone())]
                }
                Ty::Class(qtn, args) => vec![Ctor::Class(qtn.clone(), args.clone())],
                Ty::List(_) => vec![Ctor::NonExhaustive],
                Ty::Never => vec![],
                Ty::TypeVar(_) => vec![Ctor::NonExhaustive],
                _ => vec![Ctor::NonExhaustive],
            }
        }
        fn class_field_types(&self, qtn: &DeclName, _ty: &Ty) -> Vec<Ty> {
            self.classes.get(qtn).cloned().unwrap_or_default()
        }
        fn list_element_type(&self, ty: &Ty) -> Ty {
            match self.expand_alias(ty) {
                Ty::List(e) => (*e).clone(),
                t => t,
            }
        }
    }

    fn qtn(name: &str) -> DeclName {
        crate::test_heads::new(Name::new("user"), vec![], Name::new(name))
    }
    fn class_ty(q: &DeclName) -> Ty {
        Ty::Class(q.clone(), Box::new([]))
    }
    fn list_of(elem: Ty) -> Ty {
        Ty::List(Box::new(elem))
    }
    fn opt_of(t: Ty) -> Ty {
        Ty::optional(t)
    }
    fn union_of(ts: Vec<Ty>) -> Ty {
        Ty::Union(ts.into())
    }
    fn null_ty() -> Ty {
        Ty::Null
    }
    fn never_ty() -> Ty {
        Ty::Never
    }

    #[test]
    fn rustc_port_nested_type_union_pair() {
        let mut cx = TestingCtx::new();
        let a = qtn("A");
        let b = qtn("B");
        let pair = qtn("NestedPair");
        let a_ty = class_ty(&a);
        let b_ty = class_ty(&b);
        let e_ty = union_of(vec![a_ty.clone(), b_ty.clone()]);
        let pair_ty = class_ty(&pair);

        cx.register(a.clone(), vec![bool_ty()]);
        cx.register(b.clone(), vec![bool_ty()]);
        cx.register(pair.clone(), vec![e_ty.clone(), e_ty.clone()]);

        let variant =
            |q: &DeclName| DPat::class(q.clone(), vec![DPat::wildcard(bool_ty())], class_ty(q));
        let mk_pair =
            |left: DPat, right: DPat| DPat::class(pair.clone(), vec![left, right], pair_ty.clone());

        let report = compute_match_usefulness(
            &cx,
            &[mk_pair(variant(&a), DPat::wildcard(e_ty.clone()))],
            pair_ty.clone(),
        );
        assert!(
            !report.missing.is_empty(),
            "A(_) in the left slot must not cover B(_)"
        );

        let report = compute_match_usefulness(
            &cx,
            &[
                mk_pair(variant(&a), DPat::wildcard(e_ty.clone())),
                mk_pair(variant(&b), DPat::wildcard(e_ty.clone())),
            ],
            pair_ty.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "A(_) | B(_) in the left slot covers the whole pair"
        );

        let report = compute_match_usefulness(
            &cx,
            &[
                mk_pair(variant(&a), DPat::wildcard(e_ty.clone())),
                mk_pair(DPat::wildcard(e_ty.clone()), variant(&a)),
            ],
            pair_ty.clone(),
        );
        assert!(
            !report.missing.is_empty(),
            "A(_) in either slot still misses B(_), B(_)"
        );

        let report = compute_match_usefulness(
            &cx,
            &[
                mk_pair(variant(&a), DPat::wildcard(e_ty.clone())),
                mk_pair(DPat::wildcard(e_ty.clone()), variant(&a)),
                mk_pair(variant(&b), variant(&b)),
            ],
            pair_ty,
        );
        assert!(
            report.missing.is_empty(),
            "the explicit B(_), B(_) arm completes coverage"
        );
    }

    #[test]
    fn rustc_port_optional_pair_witnesses() {
        let mut cx = TestingCtx::new();
        let pair = qtn("OptionalPair");
        let opt_bool = opt_of(bool_ty());
        let pair_ty = class_ty(&pair);
        cx.register(pair.clone(), vec![opt_bool.clone(), opt_bool.clone()]);

        let mk_pair =
            |left: DPat, right: DPat| DPat::class(pair.clone(), vec![left, right], pair_ty.clone());

        let report = compute_match_usefulness(&cx, &[], pair_ty.clone());
        let witnesses: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert_eq!(
            witnesses.len(),
            1,
            "an empty match should produce one wildcard-shaped witness, got {witnesses:?}"
        );
        assert!(
            witnesses[0].contains("OptionalPair") && witnesses[0].matches('_').count() >= 2,
            "expected Pair(_, _) style witness, got {:?}",
            witnesses
        );

        let false_false = mk_pair(
            DPat::type_test(bool_lit(false), opt_bool.clone()),
            DPat::type_test(bool_lit(false), opt_bool.clone()),
        );
        let report = compute_match_usefulness(&cx, &[false_false], pair_ty.clone());
        let witnesses: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();

        assert_eq!(
            witnesses.len(),
            8,
            "all Optional<bool> pairs except false/false should be missing"
        );
        for expected in [
            "OptionalPair { true, true }",
            "OptionalPair { true, false }",
            "OptionalPair { true, null }",
            "OptionalPair { false, true }",
            "OptionalPair { false, null }",
            "OptionalPair { null, true }",
            "OptionalPair { null, false }",
            "OptionalPair { null, null }",
        ] {
            assert!(
                witnesses.iter().any(|w| w == expected),
                "expected {expected} in witnesses, got {witnesses:?}"
            );
        }

        let any_false = mk_pair(
            DPat::wildcard(opt_bool.clone()),
            DPat::type_test(bool_lit(false), opt_bool.clone()),
        );
        let report = compute_match_usefulness(&cx, &[any_false], pair_ty);
        let witnesses: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert_eq!(
            witnesses.len(),
            2,
            "all pairs with a non-false right side should be missing"
        );
        for expected in ["OptionalPair { _, true }", "OptionalPair { _, null }"] {
            assert!(
                witnesses.iter().any(|w| w == expected),
                "expected {expected} in witnesses, got {witnesses:?}"
            );
        }
    }

    #[test]
    fn rustc_port_empty_variant_payloads_are_ignored() {
        let mut cx = TestingCtx::new();
        let ok = qtn("NeverOk");
        let err = qtn("NeverErr");
        let pair = qtn("NeverPair");
        let ok_ty = class_ty(&ok);
        let err_ty = class_ty(&err);
        let result_ty = union_of(vec![ok_ty.clone(), err_ty.clone()]);
        let pair_ty = class_ty(&pair);

        cx.register(ok.clone(), vec![bool_ty()]);
        cx.register(err.clone(), vec![never_ty()]);
        cx.register(pair.clone(), vec![bool_ty(), result_ty.clone()]);

        let ok_any = || DPat::class(ok.clone(), vec![DPat::wildcard(bool_ty())], ok_ty.clone());

        let report = compute_match_usefulness(&cx, &[ok_any()], result_ty.clone());
        assert!(
            report.missing.is_empty(),
            "Ok(_) should exhaust Result<bool, Never>; got {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let mk_pair = |b: bool| {
            DPat::class(
                pair.clone(),
                vec![DPat::type_test(bool_lit(b), bool_ty()), ok_any()],
                pair_ty.clone(),
            )
        };
        let report = compute_match_usefulness(&cx, &[mk_pair(true), mk_pair(false)], pair_ty);
        assert!(
            report.missing.is_empty(),
            "covering bool with Ok(_) should exhaust (bool, Result<bool, Never>)"
        );
    }

    #[test]
    fn rustc_port_bool_empty_match_witnesses() {
        let cx = TestingCtx::new();
        let report = compute_match_usefulness(&cx, &[], bool_ty());
        let witnesses: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert_eq!(witnesses, vec!["true", "false"]);
    }

    #[test]
    fn rustc_port_large_enum_type_union_with_trailing_wildcard() {
        let mut cx = TestingCtx::new();
        let names = [
            "V00", "V01", "V02", "V03", "V04", "V05", "V06", "V07", "V08", "V09", "V10", "V11",
            "V12", "V13", "V14", "V15", "V16", "V17", "V18", "V19",
        ];
        let variants: Vec<_> = names.iter().map(|name| qtn(name)).collect();
        for variant in &variants {
            cx.register(variant.clone(), vec![bool_ty()]);
        }
        let scrut = union_of(variants.iter().map(class_ty).collect());
        let mut arms: Vec<_> = variants
            .iter()
            .map(|variant| {
                DPat::class(
                    variant.clone(),
                    vec![DPat::wildcard(bool_ty())],
                    class_ty(variant),
                )
            })
            .collect();
        arms.push(DPat::wildcard(scrut.clone()));

        let report = compute_match_usefulness(&cx, &arms, scrut);
        assert!(report.missing.is_empty());
        assert_eq!(report.unreachable_arms, vec![ArmId(20)]);
    }

    #[test]
    fn rustc_port_slice_prefix_then_wildcard_keeps_short_length_reachable() {
        let cx = TestingCtx::new();
        let scrut = list_of(bool_ty());
        let non_empty = DPat::slice(
            SliceShape::Variable {
                prefix: 1,
                suffix: 0,
            },
            vec![DPat::wildcard(bool_ty())],
            scrut.clone(),
        );
        let wildcard = DPat::wildcard(scrut.clone());

        let report = compute_match_usefulness(&cx, &[non_empty, wildcard], scrut);
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.is_empty(),
            "the wildcard arm covers the empty-list case"
        );
    }

    #[test]
    fn testing_1_cartesian_quad_all_combos() {
        let mut cx = TestingCtx::new();
        let q = qtn("Quad");
        cx.register(q.clone(), vec![bool_ty(), bool_ty(), bool_ty(), bool_ty()]);
        let qty = class_ty(&q);

        let combo = |a, b, c, d| {
            DPat::class(
                q.clone(),
                vec![
                    DPat::type_test(bool_lit(a), bool_ty()),
                    DPat::type_test(bool_lit(b), bool_ty()),
                    DPat::type_test(bool_lit(c), bool_ty()),
                    DPat::type_test(bool_lit(d), bool_ty()),
                ],
                qty.clone(),
            )
        };

        let mut arms = Vec::new();
        for i in 0..16 {
            arms.push(combo(i & 1 != 0, i & 2 != 0, i & 4 != 0, i & 8 != 0));
        }
        let report = compute_match_usefulness(&cx, &arms, qty.clone());
        assert!(
            report.missing.is_empty(),
            "expected exhaustive, got {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let mut arms = Vec::new();
        for i in 0..16 {
            if i == (1 | 4) {
                continue;
            }
            arms.push(combo(i & 1 != 0, i & 2 != 0, i & 4 != 0, i & 8 != 0));
        }
        let report = compute_match_usefulness(&cx, &arms, qty.clone());
        assert_eq!(report.missing.len(), 1, "expected one missing case");
        let w = report.missing[0].render(&crate::test_heads::viewpoint());
        assert!(
            w.contains("true") && w.contains("false"),
            "witness should mention both truth values, got {}",
            w
        );
    }

    #[test]
    fn testing_1b_wildcard_in_class_field() {
        let mut cx = TestingCtx::new();
        let q = qtn("Pair");
        cx.register(q.clone(), vec![bool_ty(), bool_ty()]);
        let qty = class_ty(&q);

        let arm1 = DPat::class(
            q.clone(),
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::wildcard(bool_ty()),
            ],
            qty.clone(),
        );
        let arm2 = DPat::class(
            q.clone(),
            vec![
                DPat::type_test(bool_lit(false), bool_ty()),
                DPat::wildcard(bool_ty()),
            ],
            qty.clone(),
        );

        let report = compute_match_usefulness(&cx, &[arm1, arm2], qty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_2_variable_prefix_suffix() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());

        let arm1 = DPat::slice(
            SliceShape::Variable {
                prefix: 1,
                suffix: 1,
            },
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::type_test(bool_lit(false), bool_ty()),
            ],
            arr.clone(),
        );
        let arm2 = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            arr.clone(),
        );

        let report = compute_match_usefulness(&cx, &[arm1, arm2], arr);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(
            report.unreachable_arms.is_empty(),
            "no arms should be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_3_mixed_lengths() {
        let cx = TestingCtx::new();
        let arr = list_of(int_ty());

        let arm0 = DPat::slice(SliceShape::Fixed(0), vec![], arr.clone());
        let arm1 = DPat::slice(
            SliceShape::Fixed(1),
            vec![DPat::wildcard(int_ty())],
            arr.clone(),
        );
        let arm2 = DPat::slice(
            SliceShape::Fixed(2),
            vec![DPat::wildcard(int_ty()), DPat::wildcard(int_ty())],
            arr.clone(),
        );
        let arm3plus = DPat::slice(
            SliceShape::Variable {
                prefix: 3,
                suffix: 0,
            },
            vec![
                DPat::wildcard(int_ty()),
                DPat::wildcard(int_ty()),
                DPat::wildcard(int_ty()),
            ],
            arr.clone(),
        );

        let report = compute_match_usefulness(
            &cx,
            &[arm0.clone(), arm1.clone(), arm2.clone(), arm3plus.clone()],
            arr.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(
            &cx,
            &[arm0.clone(), arm1.clone(), arm3plus.clone()],
            arr.clone(),
        );
        assert!(
            !report.missing.is_empty(),
            "expected non-exhaustive when [_, _] is missing"
        );

        let arm_lit = DPat::slice(
            SliceShape::Fixed(2),
            vec![
                DPat::type_test(int_lit(1), int_ty()),
                DPat::type_test(int_lit(2), int_ty()),
            ],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm0, arm1, arm2, arm_lit, arm3plus], arr);
        assert!(
            report.unreachable_arms.contains(&ArmId(3)),
            "arm 3 (literal pair after wildcard pair) should be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_4_array_of_classes() {
        let mut cx = TestingCtx::new();
        let r = qtn("Result");
        cx.register(r.clone(), vec![bool_ty(), bool_ty()]);
        let result_ty = class_ty(&r);
        let arr = list_of(result_ty.clone());

        let make_class = |ok: bool, val: Option<bool>| {
            DPat::class(
                r.clone(),
                vec![
                    DPat::type_test(bool_lit(ok), bool_ty()),
                    match val {
                        Some(v) => DPat::type_test(bool_lit(v), bool_ty()),
                        None => DPat::wildcard(bool_ty()),
                    },
                ],
                result_ty.clone(),
            )
        };

        let len0 = DPat::slice(SliceShape::Fixed(0), vec![], arr.clone());
        let len1_ok = DPat::slice(
            SliceShape::Fixed(1),
            vec![make_class(true, None)],
            arr.clone(),
        );
        let len1_err = DPat::slice(
            SliceShape::Fixed(1),
            vec![make_class(false, None)],
            arr.clone(),
        );
        let len2plus = DPat::slice(
            SliceShape::Variable {
                prefix: 2,
                suffix: 0,
            },
            vec![
                DPat::wildcard(result_ty.clone()),
                DPat::wildcard(result_ty.clone()),
            ],
            arr.clone(),
        );

        let report = compute_match_usefulness(
            &cx,
            &[
                len0.clone(),
                len1_ok.clone(),
                len1_err.clone(),
                len2plus.clone(),
            ],
            arr.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(&cx, &[len0, len1_ok, len2plus], arr);
        assert!(
            !report.missing.is_empty(),
            "expected missing when len-1 false-ok arm dropped"
        );
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s.contains("false")),
            "witness should mention the missing false-ok class case, got {:?}",
            strs
        );
    }

    #[test]
    fn testing_5_class_with_array_field() {
        let mut cx = TestingCtx::new();
        let c = qtn("Container");
        let arr = list_of(bool_ty());
        cx.register(c.clone(), vec![bool_ty(), arr.clone()]);
        let cty = class_ty(&c);

        let cont = |tag: bool, items: DPat| {
            DPat::class(
                c.clone(),
                vec![DPat::type_test(bool_lit(tag), bool_ty()), items],
                cty.clone(),
            )
        };
        let true_empty = cont(true, DPat::slice(SliceShape::Fixed(0), vec![], arr.clone()));
        let true_nonempty = cont(
            true,
            DPat::slice(
                SliceShape::Variable {
                    prefix: 1,
                    suffix: 0,
                },
                vec![DPat::wildcard(bool_ty())],
                arr.clone(),
            ),
        );
        let false_any = cont(false, DPat::wildcard(arr.clone()));

        let report = compute_match_usefulness(
            &cx,
            &[true_empty.clone(), true_nonempty.clone(), false_any.clone()],
            cty.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(&cx, &[true_nonempty, false_any], cty);
        assert!(
            !report.missing.is_empty(),
            "expected missing when (tag: true, items: []) dropped"
        );
    }

    #[test]
    fn testing_6_double_optional() {
        let cx = TestingCtx::new();
        let inner = opt_of(bool_ty());
        let outer = opt_of(inner.clone());

        let null = DPat::type_test(null_ty(), outer.clone());
        let inner_null = DPat::type_test(null_ty(), outer.clone());
        let bool_true = DPat::type_test(bool_lit(true), outer.clone());
        let bool_false = DPat::type_test(bool_lit(false), outer.clone());

        let report = compute_match_usefulness(
            &cx,
            &[null.clone(), bool_true.clone(), bool_false.clone()],
            outer.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "with three-case enumeration this should be exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        let report =
            compute_match_usefulness(&cx, &[null, inner_null, bool_true, bool_false], outer);
        assert!(
            report.unreachable_arms.contains(&ArmId(1)),
            "duplicate null arm should be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_7_or_pattern_unreachable() {
        let cx = TestingCtx::new();
        let scrut = union_of(vec![int_lit(1), int_lit(2), int_lit(3)]);

        let arm0_a = DPat::type_test(int_lit(1), scrut.clone());
        let arm0_b = DPat::type_test(int_lit(2), scrut.clone());
        let arm1 = DPat::type_test(int_lit(2), scrut.clone());
        let arm2 = DPat::type_test(int_lit(3), scrut.clone());

        let report = compute_match_usefulness(&cx, &[arm0_a, arm0_b, arm1, arm2], scrut);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(
            report.unreachable_arms.contains(&ArmId(2)),
            "row 2 (duplicate `2`) should be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_8_discriminated_union() {
        let mut cx = TestingCtx::new();
        let ok = qtn("Ok");
        let err = qtn("Err");
        cx.register(ok.clone(), vec![bool_ty()]);
        cx.register(err.clone(), vec![int_ty()]);
        let ok_ty = class_ty(&ok);
        let err_ty = class_ty(&err);
        let scrut = union_of(vec![ok_ty.clone(), err_ty.clone()]);

        let mk_ok = |v: bool| {
            DPat::class(
                ok.clone(),
                vec![DPat::type_test(bool_lit(v), bool_ty())],
                ok_ty.clone(),
            )
        };
        let any_err = DPat::class(err.clone(), vec![DPat::wildcard(int_ty())], err_ty.clone());

        let report = compute_match_usefulness(
            &cx,
            &[mk_ok(true), mk_ok(false), any_err.clone()],
            scrut.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(&cx, &[mk_ok(true), any_err], scrut);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s.contains("Ok") && s.contains("false")),
            "expected `Ok {{ val: false }}` in missing, got {:?}",
            strs
        );
    }

    #[test]
    fn testing_9_generic_substitution() {
        let mut cx = TestingCtx::new();
        let w_int = qtn("WrapperInt");
        let w_bool = qtn("WrapperBool");
        cx.register(w_int.clone(), vec![int_ty()]);
        cx.register(w_bool.clone(), vec![bool_ty()]);

        let scrut = class_ty(&w_int);
        let arms = vec![DPat::class(
            w_int.clone(),
            vec![DPat::wildcard(int_ty())],
            scrut.clone(),
        )];
        let report = compute_match_usefulness(&cx, &arms, scrut);
        assert!(
            report.missing.is_empty(),
            "wildcard inner should be exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let scrut = class_ty(&w_bool);
        let arms = vec![
            DPat::class(
                w_bool.clone(),
                vec![DPat::type_test(bool_lit(true), bool_ty())],
                scrut.clone(),
            ),
            DPat::class(
                w_bool.clone(),
                vec![DPat::type_test(bool_lit(false), bool_ty())],
                scrut.clone(),
            ),
        ];
        let report = compute_match_usefulness(&cx, &arms, scrut);
        assert!(
            report.missing.is_empty(),
            "bool inner with both literals should be exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_10_witness_exact_rendering() {
        let mut cx = TestingCtx::new();
        let p = qtn("Pair");
        cx.register(p.clone(), vec![bool_ty(), bool_ty()]);
        let pty = class_ty(&p);

        let arm = DPat::class(
            p.clone(),
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::type_test(bool_lit(true), bool_ty()),
            ],
            pty.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm], pty);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert_eq!(strs.len(), 3, "expected 3 missing combos, got {:?}", strs);
        for s in &strs {
            assert!(
                s.contains("Pair") || s.contains("user.Pair"),
                "missing should render with class qualified name, got {}",
                s
            );
        }
    }

    #[test]
    fn testing_11_deep_nesting() {
        let mut cx = TestingCtx::new();
        let a = qtn("A");
        let b = qtn("B");
        let c = qtn("C");
        cx.register(c.clone(), vec![bool_ty()]);
        let c_ty = class_ty(&c);
        cx.register(b.clone(), vec![list_of(c_ty.clone())]);
        let b_ty = class_ty(&b);
        cx.register(a.clone(), vec![b_ty.clone()]);
        let a_ty = class_ty(&a);

        let arm = DPat::class(
            a.clone(),
            vec![DPat::class(
                b.clone(),
                vec![DPat::slice(
                    SliceShape::Fixed(0),
                    vec![],
                    list_of(c_ty.clone()),
                )],
                b_ty.clone(),
            )],
            a_ty.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm], a_ty);
        assert!(
            !report.missing.is_empty(),
            "expected missing length-≥1 nested cases"
        );
    }

    #[test]
    fn testing_12a_empty_only_arm_for_list() {
        let cx = TestingCtx::new();
        let arr = list_of(int_ty());
        let arm = DPat::slice(SliceShape::Fixed(0), vec![], arr.clone());
        let report = compute_match_usefulness(&cx, &[arm], arr);
        assert!(
            !report.missing.is_empty(),
            "non-empty arrays should be missing"
        );
    }

    #[test]
    fn testing_12b_never_zero_arms_exhaustive() {
        let cx = TestingCtx::new();
        let never = Ty::Never;
        let report = compute_match_usefulness(&cx, &[], never);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn testing_13_var_covers_fixed_unreachable() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let any = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            arr.clone(),
        );
        let one_true = DPat::slice(
            SliceShape::Fixed(1),
            vec![DPat::type_test(bool_lit(true), bool_ty())],
            arr.clone(),
        );

        let report = compute_match_usefulness(&cx, &[any, one_true], arr);
        assert!(report.missing.is_empty(), "expected exhaustive");
        assert!(
            report.unreachable_arms.contains(&ArmId(1)),
            "second arm `[true]` must be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_14_two_vars_redundant_coverage() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let pre = DPat::slice(
            SliceShape::Variable {
                prefix: 1,
                suffix: 0,
            },
            vec![DPat::wildcard(bool_ty())],
            arr.clone(),
        );
        let suf = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 1,
            },
            vec![DPat::wildcard(bool_ty())],
            arr.clone(),
        );

        let report = compute_match_usefulness(&cx, &[pre, suf], arr);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s == "[]"),
            "expected `[]` missing, got {:?}",
            strs
        );
        assert!(
            report.unreachable_arms.contains(&ArmId(1)),
            "second arm covers no new values; should be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_15_prefix_only_var_misses_zero() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let arm = DPat::slice(
            SliceShape::Variable {
                prefix: 1,
                suffix: 0,
            },
            vec![DPat::wildcard(bool_ty())],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm], arr);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s == "[]"),
            "expected `[]` missing for `[_, ..rest]` only, got {:?}",
            strs
        );
    }

    #[test]
    fn testing_16_arity2_var_misses_short_lengths() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let arm = DPat::slice(
            SliceShape::Variable {
                prefix: 2,
                suffix: 0,
            },
            vec![DPat::wildcard(bool_ty()), DPat::wildcard(bool_ty())],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm], arr);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s == "[]"),
            "expected `[]` missing, got {:?}",
            strs
        );
        let has_length_one = strs.iter().any(|s| {
            s.starts_with('[')
                && s.ends_with(']')
                && !s.contains(',')
                && !s.contains("..")
                && s.len() > 2
        });
        assert!(
            has_length_one,
            "expected a length-1 witness in missing, got {:?}",
            strs
        );
    }

    #[test]
    fn testing_17_var_covers_long_fixed() {
        let cx = TestingCtx::new();
        let arr = list_of(int_ty());
        let any = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            arr.clone(),
        );
        let pair = DPat::slice(
            SliceShape::Fixed(2),
            vec![DPat::wildcard(int_ty()), DPat::wildcard(int_ty())],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[any, pair], arr);
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.contains(&ArmId(1)),
            "fixed pair after variable any must be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_18_asymmetric_var() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let var31 = DPat::slice(
            SliceShape::Variable {
                prefix: 3,
                suffix: 1,
            },
            vec![
                DPat::wildcard(bool_ty()),
                DPat::wildcard(bool_ty()),
                DPat::wildcard(bool_ty()),
                DPat::wildcard(bool_ty()),
            ],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[var31.clone()], arr.clone());
        assert!(
            !report.missing.is_empty(),
            "Var{{3,1}} alone should leave shorter lengths missing"
        );

        let any = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[var31, any], arr);
        assert!(
            report.missing.is_empty(),
            "with `[..r]` added, should be exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_19_slice_of_slices() {
        let cx = TestingCtx::new();
        let inner_ty = list_of(bool_ty());
        let outer_ty = list_of(inner_ty.clone());

        let outer_one_inner =
            |inner_pat: DPat| DPat::slice(SliceShape::Fixed(1), vec![inner_pat], outer_ty.clone());
        let inner_pat = |a: bool, b: Option<bool>| {
            DPat::slice(
                SliceShape::Fixed(2),
                vec![
                    DPat::type_test(bool_lit(a), bool_ty()),
                    match b {
                        Some(v) => DPat::type_test(bool_lit(v), bool_ty()),
                        None => DPat::wildcard(bool_ty()),
                    },
                ],
                inner_ty.clone(),
            )
        };
        let arm1 = outer_one_inner(inner_pat(true, None));
        let arm2 = outer_one_inner(inner_pat(false, Some(true)));
        let arm3 = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            outer_ty.clone(),
        );

        let report = compute_match_usefulness(&cx, &[arm1, arm2, arm3], outer_ty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(
            !report.unreachable_arms.contains(&ArmId(0)),
            "arm 0 should be useful"
        );
        assert!(
            !report.unreachable_arms.contains(&ArmId(1)),
            "arm 1 should be useful"
        );
    }

    #[test]
    fn testing_20_array_of_class_destructure() {
        let mut cx = TestingCtx::new();
        let p = qtn("Pair");
        cx.register(p.clone(), vec![bool_ty(), bool_ty()]);
        let pty = class_ty(&p);
        let arr = list_of(pty.clone());

        let pair = |a: bool| {
            DPat::class(
                p.clone(),
                vec![
                    DPat::type_test(bool_lit(a), bool_ty()),
                    DPat::wildcard(bool_ty()),
                ],
                pty.clone(),
            )
        };
        let len0 = DPat::slice(SliceShape::Fixed(0), vec![], arr.clone());
        let len1_true = DPat::slice(SliceShape::Fixed(1), vec![pair(true)], arr.clone());
        let len1_false = DPat::slice(SliceShape::Fixed(1), vec![pair(false)], arr.clone());
        let len2plus = DPat::slice(
            SliceShape::Variable {
                prefix: 2,
                suffix: 0,
            },
            vec![DPat::wildcard(pty.clone()), DPat::wildcard(pty.clone())],
            arr.clone(),
        );

        let report = compute_match_usefulness(
            &cx,
            &[
                len0.clone(),
                len1_true.clone(),
                len1_false.clone(),
                len2plus.clone(),
            ],
            arr.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(&cx, &[len0, len1_true, len2plus], arr);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s.contains("false")),
            "expected witness mentioning `false` (the missing pair), got {:?}",
            strs
        );
    }

    #[test]
    fn testing_21_class_with_var_slice_field() {
        let mut cx = TestingCtx::new();
        let h = qtn("Holder");
        let arr = list_of(bool_ty());
        cx.register(h.clone(), vec![arr.clone()]);
        let hty = class_ty(&h);

        let arm = DPat::class(
            h.clone(),
            vec![DPat::slice(
                SliceShape::Variable {
                    prefix: 0,
                    suffix: 0,
                },
                vec![],
                arr,
            )],
            hty.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm], hty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_22_empty_class() {
        let mut cx = TestingCtx::new();
        let e = qtn("Empty");
        cx.register(e.clone(), vec![]);
        let ety = class_ty(&e);

        let arm = DPat::class(e.clone(), vec![], ety.clone());
        let report = compute_match_usefulness(&cx, &[arm], ety);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn testing_23_class_slice_class_nesting() {
        let mut cx = TestingCtx::new();
        let outer = qtn("Outer");
        let inner = qtn("Inner");
        cx.register(inner.clone(), vec![bool_ty()]);
        let inner_ty = class_ty(&inner);
        let inner_arr = list_of(inner_ty.clone());
        cx.register(outer.clone(), vec![inner_arr.clone()]);
        let outer_ty = class_ty(&outer);

        let mk_inner = |v: bool| {
            DPat::class(
                inner.clone(),
                vec![DPat::type_test(bool_lit(v), bool_ty())],
                inner_ty.clone(),
            )
        };
        let arm = DPat::class(
            outer.clone(),
            vec![DPat::slice(
                SliceShape::Fixed(1),
                vec![mk_inner(true)],
                inner_arr.clone(),
            )],
            outer_ty.clone(),
        );
        let report = compute_match_usefulness(&cx, &[arm], outer_ty);
        assert!(
            !report.missing.is_empty(),
            "expected non-exhaustive; only one deep path covered"
        );
    }

    #[test]
    fn testing_24_wildcard_makes_structural_unreachable() {
        let mut cx = TestingCtx::new();
        let p = qtn("Pair");
        cx.register(p.clone(), vec![bool_ty(), bool_ty()]);
        let pty = class_ty(&p);

        let any = DPat::wildcard(pty.clone());
        let specific = DPat::class(
            p.clone(),
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::type_test(bool_lit(false), bool_ty()),
            ],
            pty.clone(),
        );
        let report = compute_match_usefulness(&cx, &[any, specific], pty);
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.contains(&ArmId(1)),
            "specific class arm after wildcard must be unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_25_no_top_wildcard_exhaustive() {
        let mut cx = TestingCtx::new();
        let p = qtn("Pair");
        cx.register(p.clone(), vec![bool_ty(), bool_ty()]);
        let pty = class_ty(&p);

        let mk = |a: bool| {
            DPat::class(
                p.clone(),
                vec![
                    DPat::type_test(bool_lit(a), bool_ty()),
                    DPat::wildcard(bool_ty()),
                ],
                pty.clone(),
            )
        };
        let report = compute_match_usefulness(&cx, &[mk(true), mk(false)], pty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_27_8bit_cartesian() {
        let mut cx = TestingCtx::new();
        let q = qtn("Octet");
        cx.register(q.clone(), vec![bool_ty(); 8]);
        let qty = class_ty(&q);

        let combo = |bits: u8| {
            DPat::class(
                q.clone(),
                (0..8)
                    .map(|i| DPat::type_test(bool_lit((bits >> i) & 1 != 0), bool_ty()))
                    .collect(),
                qty.clone(),
            )
        };

        let arms: Vec<DPat> = (0u8..=255).map(combo).collect();
        let report = compute_match_usefulness(&cx, &arms, qty.clone());
        assert!(
            report.missing.is_empty(),
            "256 arms should be exhaustive: {} missing",
            report.missing.len()
        );
        assert!(report.unreachable_arms.is_empty());

        let arms: Vec<DPat> = (0u8..=255).filter(|b| *b != 180).map(combo).collect();
        let report = compute_match_usefulness(&cx, &arms, qty);
        assert_eq!(
            report.missing.len(),
            1,
            "expected exactly one missing case after dropping combo 180; got {}",
            report.missing.len()
        );
    }

    #[test]
    fn testing_28_linked_list_recursion() {
        let mut cx = TestingCtx::new();
        let n = qtn("Node");
        let n_ty = class_ty(&n);
        let opt_n = opt_of(n_ty.clone());
        cx.register(n.clone(), vec![bool_ty(), opt_n.clone()]);

        let scrut = opt_n.clone();

        let null_top = DPat::type_test(null_ty(), scrut.clone());
        let some_any = DPat::class(
            n.clone(),
            vec![DPat::wildcard(bool_ty()), DPat::wildcard(opt_n.clone())],
            n_ty.clone(),
        );
        let arms = vec![null_top.clone(), some_any.clone()];

        let report = compute_match_usefulness(&cx, &arms, scrut.clone());
        assert!(
            report.missing.is_empty(),
            "expected exhaustive (null + Some(_)): {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(&cx, &[null_top], scrut);
        let strs: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert!(
            strs.iter().any(|s| s.contains("Node")),
            "expected Node-related witness, got {:?}",
            strs
        );
    }

    #[test]
    fn testing_29_5level_deep_nesting() {
        let mut cx = TestingCtx::new();
        let e = qtn("E");
        cx.register(e.clone(), vec![bool_ty()]);
        let e_ty = class_ty(&e);
        let d = qtn("D");
        cx.register(d.clone(), vec![e_ty.clone()]);
        let d_ty = class_ty(&d);
        let c = qtn("C");
        cx.register(c.clone(), vec![d_ty.clone()]);
        let c_ty = class_ty(&c);
        let b = qtn("B");
        cx.register(b.clone(), vec![c_ty.clone()]);
        let b_ty = class_ty(&b);
        let a = qtn("A");
        cx.register(a.clone(), vec![b_ty.clone()]);
        let a_ty = class_ty(&a);

        let mk = |v: bool| {
            DPat::class(
                a.clone(),
                vec![DPat::class(
                    b.clone(),
                    vec![DPat::class(
                        c.clone(),
                        vec![DPat::class(
                            d.clone(),
                            vec![DPat::class(
                                e.clone(),
                                vec![DPat::type_test(bool_lit(v), bool_ty())],
                                e_ty.clone(),
                            )],
                            d_ty.clone(),
                        )],
                        c_ty.clone(),
                    )],
                    b_ty.clone(),
                )],
                a_ty.clone(),
            )
        };

        let report = compute_match_usefulness(&cx, &[mk(true), mk(false)], a_ty.clone());
        assert!(
            report.missing.is_empty(),
            "both leaf bools should be exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let report = compute_match_usefulness(&cx, &[mk(true)], a_ty);
        assert_eq!(
            report.missing.len(),
            1,
            "exactly one missing — the inner-false case"
        );
        let s = report.missing[0].render(&crate::test_heads::viewpoint());
        assert!(
            s.contains("A")
                && s.contains("B")
                && s.contains("C")
                && s.contains("D")
                && s.contains("E"),
            "witness should mention all 5 class levels, got {}",
            s
        );
        assert!(
            s.contains("false"),
            "witness should mention false at the leaf, got {}",
            s
        );
    }

    #[test]
    fn testing_30_3d_slice() {
        let cx = TestingCtx::new();
        let lvl1 = list_of(bool_ty());
        let lvl2 = list_of(lvl1.clone());
        let lvl3 = list_of(lvl2.clone());

        let inner_true = DPat::slice(
            SliceShape::Fixed(1),
            vec![DPat::type_test(bool_lit(true), bool_ty())],
            lvl1.clone(),
        );
        let mid = DPat::slice(SliceShape::Fixed(1), vec![inner_true], lvl2.clone());
        let outer = DPat::slice(SliceShape::Fixed(1), vec![mid], lvl3.clone());

        let any = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            lvl3.clone(),
        );

        let report = compute_match_usefulness(&cx, &[outer, any], lvl3.clone());
        assert!(
            report.missing.is_empty(),
            "expected exhaustive with `[..]` catch-all: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(report.unreachable_arms.is_empty());

        let inner_true2 = DPat::slice(
            SliceShape::Fixed(1),
            vec![DPat::type_test(bool_lit(true), bool_ty())],
            lvl1.clone(),
        );
        let mid2 = DPat::slice(SliceShape::Fixed(1), vec![inner_true2], lvl2.clone());
        let outer2 = DPat::slice(SliceShape::Fixed(1), vec![mid2], lvl3.clone());
        let report = compute_match_usefulness(&cx, &[outer2], lvl3);
        assert!(!report.missing.is_empty());
    }

    #[test]
    fn testing_31_subsumption_redundancy() {
        let mut cx = TestingCtx::new();
        let p = qtn("Pair");
        cx.register(p.clone(), vec![bool_ty(), bool_ty()]);
        let pty = class_ty(&p);

        let mk = |a: Option<bool>, b: Option<bool>| {
            DPat::class(
                p.clone(),
                vec![
                    a.map_or(DPat::wildcard(bool_ty()), |v| {
                        DPat::type_test(bool_lit(v), bool_ty())
                    }),
                    b.map_or(DPat::wildcard(bool_ty()), |v| {
                        DPat::type_test(bool_lit(v), bool_ty())
                    }),
                ],
                pty.clone(),
            )
        };
        let a_true_any = mk(Some(true), None);
        let any_b_false = mk(None, Some(false));
        let t_f = mk(Some(true), Some(false));
        let f_t = mk(Some(false), Some(true));

        let report =
            compute_match_usefulness(&cx, &[a_true_any.clone(), any_b_false.clone()], pty.clone());
        assert_eq!(report.missing.len(), 1);
        let s = report.missing[0].render(&crate::test_heads::viewpoint());
        assert!(s.contains("false") && s.contains("true"), "got {}", s);

        let report = compute_match_usefulness(
            &cx,
            &[a_true_any.clone(), any_b_false.clone(), t_f.clone()],
            pty.clone(),
        );
        assert!(
            report.unreachable_arms.contains(&ArmId(2)),
            "third arm `(T,F)` is subsumed; expected unreachable, got {:?}",
            report.unreachable_arms
        );

        let report = compute_match_usefulness(&cx, &[a_true_any, any_b_false, f_t], pty);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn testing_32_alphabet_union() {
        let mut cx = TestingCtx::new();
        let names = [
            "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O",
        ];
        let qtns: Vec<_> = names.iter().map(|n| qtn(n)).collect();
        for q in &qtns {
            cx.register(q.clone(), vec![]);
        }
        let scrut = union_of(qtns.iter().map(class_ty).collect());

        let arms_all: Vec<_> = qtns
            .iter()
            .map(|q| DPat::class(q.clone(), vec![], class_ty(q)))
            .collect();
        let report = compute_match_usefulness(&cx, &arms_all, scrut.clone());
        assert!(report.missing.is_empty());

        let arms: Vec<_> = qtns
            .iter()
            .filter(|q| q.name().as_str() != "G")
            .map(|q| DPat::class(q.clone(), vec![], class_ty(q)))
            .collect();
        let report = compute_match_usefulness(&cx, &arms, scrut);
        assert_eq!(report.missing.len(), 1);
        let s = report.missing[0].render(&crate::test_heads::viewpoint());
        assert!(s.contains("G"), "expected G in missing witness, got {}", s);
    }

    #[test]
    fn testing_33_alternating_structural() {
        let mut cx = TestingCtx::new();
        let i = qtn("I");
        cx.register(i.clone(), vec![bool_ty()]);
        let i_ty = class_ty(&i);
        let i_arr = list_of(i_ty.clone());
        let m = qtn("M");
        cx.register(m.clone(), vec![i_arr.clone()]);
        let m_ty = class_ty(&m);
        let m_arr = list_of(m_ty.clone());
        let o = qtn("O");
        cx.register(o.clone(), vec![m_arr.clone()]);
        let o_ty = class_ty(&o);

        let inner = DPat::class(
            i.clone(),
            vec![DPat::type_test(bool_lit(true), bool_ty())],
            i_ty.clone(),
        );
        let inner_arr_one = DPat::slice(SliceShape::Fixed(1), vec![inner], i_arr.clone());
        let mid = DPat::class(m.clone(), vec![inner_arr_one], m_ty.clone());
        let mid_arr_one = DPat::slice(SliceShape::Fixed(1), vec![mid], m_arr.clone());
        let outer = DPat::class(o.clone(), vec![mid_arr_one], o_ty.clone());

        let report = compute_match_usefulness(&cx, &[outer], o_ty);
        assert!(
            !report.missing.is_empty(),
            "single deep arm should leave many missing"
        );
    }

    #[test]
    fn testing_34_wide_variable_slice() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let var53 = DPat::slice(
            SliceShape::Variable {
                prefix: 5,
                suffix: 3,
            },
            (0..8).map(|_| DPat::wildcard(bool_ty())).collect(),
            arr.clone(),
        );
        let any = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 0,
            },
            vec![],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[var53, any], arr);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_35_partial_wildcard_cartesian() {
        let mut cx = TestingCtx::new();
        let t = qtn("Triple");
        cx.register(t.clone(), vec![bool_ty(), bool_ty(), bool_ty()]);
        let tty = class_ty(&t);

        let mk = |a: bool, b: bool| {
            DPat::class(
                t.clone(),
                vec![
                    DPat::type_test(bool_lit(a), bool_ty()),
                    DPat::type_test(bool_lit(b), bool_ty()),
                    DPat::wildcard(bool_ty()),
                ],
                tty.clone(),
            )
        };
        let arms = vec![
            mk(true, true),
            mk(true, false),
            mk(false, true),
            mk(false, false),
        ];
        let report = compute_match_usefulness(&cx, &arms, tty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_36_64_arm_scale() {
        let mut cx = TestingCtx::new();
        let q = qtn("Sextet");
        cx.register(q.clone(), vec![bool_ty(); 6]);
        let qty = class_ty(&q);

        let combo = |bits: u8| {
            DPat::class(
                q.clone(),
                (0..6)
                    .map(|i| DPat::type_test(bool_lit((bits >> i) & 1 != 0), bool_ty()))
                    .collect(),
                qty.clone(),
            )
        };
        let arms: Vec<DPat> = (0u8..64).map(combo).collect();
        let report = compute_match_usefulness(&cx, &arms, qty);
        assert!(report.missing.is_empty());
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn testing_37_witness_uniqueness() {
        let mut cx = TestingCtx::new();
        let p = qtn("P");
        cx.register(p.clone(), vec![bool_ty(), bool_ty()]);
        let pty = class_ty(&p);
        let mk = |a: bool, b: bool| {
            DPat::class(
                p.clone(),
                vec![
                    DPat::type_test(bool_lit(a), bool_ty()),
                    DPat::type_test(bool_lit(b), bool_ty()),
                ],
                pty.clone(),
            )
        };
        let arms = vec![mk(true, true), mk(true, false), mk(false, true)];
        let report = compute_match_usefulness(&cx, &arms, pty);
        assert_eq!(
            report.missing.len(),
            1,
            "expected exactly one witness; got {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_38_mixed_deep_wide() {
        let mut cx = TestingCtx::new();
        let b = qtn("B");
        cx.register(b.clone(), vec![bool_ty(), bool_ty()]);
        let b_ty = class_ty(&b);
        let a = qtn("A");
        cx.register(a.clone(), vec![b_ty.clone(), b_ty.clone(), b_ty.clone()]);
        let a_ty = class_ty(&a);

        let mk_b = |p: bool, q: bool| {
            DPat::class(
                b.clone(),
                vec![
                    DPat::type_test(bool_lit(p), bool_ty()),
                    DPat::type_test(bool_lit(q), bool_ty()),
                ],
                b_ty.clone(),
            )
        };
        let mut arms = Vec::new();
        for px in 0..4 {
            for py in 0..4 {
                for pz in 0..4 {
                    let mk_b_n = |bits: usize| mk_b((bits & 1) != 0, (bits & 2) != 0);
                    arms.push(DPat::class(
                        a.clone(),
                        vec![mk_b_n(px), mk_b_n(py), mk_b_n(pz)],
                        a_ty.clone(),
                    ));
                }
            }
        }
        assert_eq!(arms.len(), 64);
        let report = compute_match_usefulness(&cx, &arms, a_ty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive over all 64 combos: {} missing",
            report.missing.len()
        );
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn testing_39_suffix_slice_does_not_cover_wrong_fixed_tail() {
        let cx = TestingCtx::new();
        let arr = list_of(bool_ty());
        let ends_true = DPat::slice(
            SliceShape::Variable {
                prefix: 0,
                suffix: 1,
            },
            vec![DPat::type_test(bool_lit(true), bool_ty())],
            arr.clone(),
        );
        let true_false = DPat::slice(
            SliceShape::Fixed(2),
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::type_test(bool_lit(false), bool_ty()),
            ],
            arr.clone(),
        );
        let report = compute_match_usefulness(&cx, &[ends_true, true_false], arr);
        assert!(
            !report.unreachable_arms.contains(&ArmId(1)),
            "`[true, false]` ends in false; `[..rest, true]` cannot cover it. \
             second arm must be reachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_40_or_pattern_source_arm_ids() {
        let cx = TestingCtx::new();
        let scrut = union_of(vec![int_lit(1), int_lit(2)]);

        let arm0 = DPat::or(
            vec![
                DPat::type_test(int_lit(1), scrut.clone()),
                DPat::type_test(int_lit(2), scrut.clone()),
            ],
            scrut.clone(),
        );
        let arm1 = DPat::type_test(int_lit(2), scrut.clone());

        let report = compute_match_usefulness(&cx, &[arm0, arm1], scrut);
        assert_eq!(
            report.unreachable_arms,
            vec![ArmId(1)],
            "expected source arm 1 unreachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn testing_41_deep_chain_missing_leaf() {
        let mut cx = TestingCtx::new();
        let qs: Vec<_> = (0..=257).map(|i| qtn(&format!("C{i}"))).collect();

        for i in 0..qs.len() {
            let field = if i + 1 == qs.len() {
                bool_ty()
            } else {
                class_ty(&qs[i + 1])
            };
            cx.register(qs[i].clone(), vec![field]);
        }

        let mut pat = DPat::type_test(bool_lit(true), bool_ty());
        for q in qs.iter().rev() {
            pat = DPat::class(q.clone(), vec![pat], class_ty(q));
        }

        let report = compute_match_usefulness(&cx, &[pat], class_ty(&qs[0]));
        assert!(
            !report.missing.is_empty(),
            "deep missing leaf must surface; depth guard must not silently \
             return exhaustive"
        );
    }

    #[test]
    fn testing_42_list_of_never_empty_arm_is_exhaustive() {
        let cx = TestingCtx::new();
        let never = Ty::Never;
        let arr = list_of(never);
        let empty = DPat::slice(SliceShape::Fixed(0), vec![], arr.clone());

        let report = compute_match_usefulness(&cx, &[empty], arr);
        assert!(
            report.missing.is_empty(),
            "Array<Never> only inhabits []; got missing: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_43_duplicate_ctors_deduped_in_missing() {
        let cx = TestingCtx::new();
        let outer = opt_of(opt_of(bool_ty()));

        let arms = vec![
            DPat::type_test(bool_lit(true), outer.clone()),
            DPat::type_test(bool_lit(false), outer.clone()),
        ];

        let report = compute_match_usefulness(&cx, &arms, outer);
        assert_eq!(
            report.missing.len(),
            1,
            "expected exactly one missing witness; got {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            report.missing[0].render(&crate::test_heads::viewpoint()),
            "null"
        );
    }

    #[test]
    fn testing_46_nested_uninhabited_class_empty_match_exhaustive() {
        let mut cx = TestingCtx::new();
        let inner = qtn("Inner");
        let outer = qtn("Outer");
        cx.register(inner.clone(), vec![Ty::Never]);
        cx.register(outer.clone(), vec![class_ty(&inner)]);

        let report = compute_match_usefulness(&cx, &[], class_ty(&outer));
        assert!(
            report.missing.is_empty(),
            "Outer is uninhabited via Inner; got missing {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_46c_wildcard_over_uninhabited_class_unreachable() {
        let mut cx = TestingCtx::new();
        let empty = qtn("Empty");
        cx.register(empty.clone(), vec![Ty::Never]);
        let ty = class_ty(&empty);
        let report = compute_match_usefulness(&cx, &[DPat::wildcard(ty.clone())], ty);
        assert!(
            report.missing.is_empty(),
            "got missing {:?}",
            report.missing
        );
        assert_eq!(
            report.unreachable_arms,
            vec![ArmId(0)],
            "wildcard arm over uninhabited scrutinee must be unreachable"
        );
    }

    struct UnionCtx {
        classes: std::collections::HashMap<DeclName, Vec<Ty>>,
    }
    impl UnionCtx {
        fn new() -> Self {
            Self {
                classes: std::collections::HashMap::new(),
            }
        }
        fn register(&mut self, qtn: DeclName, fields: Vec<Ty>) {
            self.classes.insert(qtn, fields);
        }
    }
    impl PatCtx for UnionCtx {
        fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor> {
            match ty {
                Ty::Bool => {
                    vec![Ctor::Type(bool_lit(true)), Ctor::Type(bool_lit(false))]
                }
                Ty::Int | Ty::Float | Ty::String => vec![Ctor::NonExhaustive],
                Ty::Null => vec![Ctor::Type(ty.clone())],
                Ty::Union(members) => members
                    .iter()
                    .map(|m| Ctor::UnionMember(m.clone()))
                    .collect(),
                Ty::Literal(_, _) | Ty::EnumVariant(_, _) => {
                    vec![Ctor::Type(ty.clone())]
                }
                Ty::Class(qtn, args) => vec![Ctor::Class(qtn.clone(), args.clone())],
                Ty::List(_) => vec![],
                Ty::Never => vec![],
                Ty::TypeVar(_) => vec![Ctor::NonExhaustive],
                _ => vec![Ctor::NonExhaustive],
            }
        }
        fn class_field_types(&self, qtn: &DeclName, _ty: &Ty) -> Vec<Ty> {
            self.classes.get(qtn).cloned().unwrap_or_default()
        }
        fn list_element_type(&self, ty: &Ty) -> Ty {
            match ty {
                Ty::List(e) => (**e).clone(),
                _ => ty.clone(),
            }
        }
    }

    #[test]
    fn testing_47_union_member_slice_wildcard_exhaustive() {
        let mut cx = UnionCtx::new();
        let cls = qtn("Cls");
        cx.register(cls.clone(), vec![]);
        let cls_ty = class_ty(&cls);
        let arr = list_of(int_ty());
        let scrut = union_of(vec![cls_ty.clone(), arr.clone()]);

        let class_arm = DPat::union_member(
            cls_ty.clone(),
            DPat::class(cls.clone(), vec![], cls_ty.clone()),
            scrut.clone(),
        );
        let slice_arm = DPat::union_member(
            arr.clone(),
            DPat::slice(
                SliceShape::Variable {
                    prefix: 0,
                    suffix: 0,
                },
                vec![],
                arr.clone(),
            ),
            scrut.clone(),
        );

        let report = compute_match_usefulness(&cx, &[class_arm, slice_arm], scrut);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_48_union_member_partial_slice_non_exhaustive() {
        let mut cx = UnionCtx::new();
        let cls = qtn("Cls");
        cx.register(cls.clone(), vec![]);
        let cls_ty = class_ty(&cls);
        let arr = list_of(int_ty());
        let scrut = union_of(vec![cls_ty.clone(), arr.clone()]);

        let class_arm = DPat::union_member(
            cls_ty.clone(),
            DPat::class(cls.clone(), vec![], cls_ty.clone()),
            scrut.clone(),
        );
        let slice_arm = DPat::union_member(
            arr.clone(),
            DPat::slice(
                SliceShape::Fixed(1),
                vec![DPat::wildcard(int_ty())],
                arr.clone(),
            ),
            scrut.clone(),
        );

        let report = compute_match_usefulness(&cx, &[class_arm, slice_arm], scrut);
        assert!(
            !report.missing.is_empty(),
            "expected non-exhaustive: only length-1 covered on list branch"
        );
    }

    #[test]
    fn testing_49_union_member_combined_slices_exhaustive() {
        let mut cx = UnionCtx::new();
        let cls = qtn("Cls");
        cx.register(cls.clone(), vec![]);
        let cls_ty = class_ty(&cls);
        let arr = list_of(int_ty());
        let scrut = union_of(vec![cls_ty.clone(), arr.clone()]);

        let class_arm = DPat::union_member(
            cls_ty.clone(),
            DPat::class(cls.clone(), vec![], cls_ty.clone()),
            scrut.clone(),
        );
        let empty_arm = DPat::union_member(
            arr.clone(),
            DPat::slice(SliceShape::Fixed(0), vec![], arr.clone()),
            scrut.clone(),
        );
        let nonempty_arm = DPat::union_member(
            arr.clone(),
            DPat::slice(
                SliceShape::Variable {
                    prefix: 1,
                    suffix: 0,
                },
                vec![DPat::wildcard(int_ty())],
                arr.clone(),
            ),
            scrut.clone(),
        );

        let report = compute_match_usefulness(&cx, &[class_arm, empty_arm, nonempty_arm], scrut);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive (Class + len-0 + len-≥1 covers all): {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_50_union_member_missing_branch() {
        let mut cx = UnionCtx::new();
        let cls = qtn("Cls");
        cx.register(cls.clone(), vec![]);
        let cls_ty = class_ty(&cls);
        let arr = list_of(int_ty());
        let scrut = union_of(vec![cls_ty.clone(), arr.clone()]);

        let class_arm = DPat::union_member(
            cls_ty.clone(),
            DPat::class(cls.clone(), vec![], cls_ty.clone()),
            scrut.clone(),
        );

        let report = compute_match_usefulness(&cx, &[class_arm], scrut);
        assert!(!report.missing.is_empty());
    }

    #[test]
    fn testing_51_union_member_wildcard_covers_all() {
        let mut cx = UnionCtx::new();
        let cls = qtn("Cls");
        cx.register(cls.clone(), vec![]);
        let cls_ty = class_ty(&cls);
        let arr = list_of(int_ty());
        let scrut = union_of(vec![cls_ty, arr]);

        let report = compute_match_usefulness(&cx, &[DPat::wildcard(scrut.clone())], scrut);
        assert!(report.missing.is_empty());
    }

    #[test]
    fn testing_46b_self_recursive_class_treated_as_inhabited() {
        let mut cx = TestingCtx::new();
        let a = qtn("A");
        let a_ty = class_ty(&a);
        cx.register(a.clone(), vec![a_ty.clone()]);

        let report = compute_match_usefulness(&cx, &[], a_ty);
        assert!(
            !report.missing.is_empty(),
            "self-recursive class is conservatively treated as inhabited"
        );
    }

    #[test]
    fn testing_45_type_alias_expansion() {
        let mut cx = TestingCtx::new();
        let foo = qtn("Foo");
        cx.register_alias(foo.clone(), bool_ty());

        let alias_ty = Ty::TypeAlias(foo.clone());

        let arms = vec![
            DPat::type_test(bool_lit(true), alias_ty.clone()),
            DPat::type_test(bool_lit(false), alias_ty.clone()),
        ];
        let report = compute_match_usefulness(&cx, &arms, alias_ty.clone());
        assert!(
            report.missing.is_empty(),
            "expected exhaustive once alias expands; got {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );

        let arms = vec![DPat::type_test(bool_lit(true), alias_ty.clone())];
        let report = compute_match_usefulness(&cx, &arms, alias_ty);
        assert_eq!(report.missing.len(), 1);
        assert!(
            report.missing[0]
                .render(&crate::test_heads::viewpoint())
                .contains("false"),
            "missing witness should mention `false`, got {}",
            report.missing[0].render(&crate::test_heads::viewpoint())
        );
    }

    #[test]
    fn testing_45b_alias_to_literal_union() {
        let mut cx = TestingCtx::new();
        let tri = qtn("Tri");
        cx.register_alias(
            tri.clone(),
            union_of(vec![int_lit(1), int_lit(2), int_lit(3)]),
        );
        let tri_ty = Ty::TypeAlias(tri);

        let arms = vec![
            DPat::type_test(int_lit(1), tri_ty.clone()),
            DPat::type_test(int_lit(2), tri_ty.clone()),
            DPat::type_test(int_lit(3), tri_ty.clone()),
        ];
        let report = compute_match_usefulness(&cx, &arms, tri_ty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_45c_alias_with_recursion_terminates() {
        let mut cx = TestingCtx::new();
        let n = qtn("Node");
        let n_ty = class_ty(&n);
        let opt_n = opt_of(n_ty.clone());
        cx.register(n.clone(), vec![bool_ty(), opt_n.clone()]);
        let alias = qtn("Tree");
        cx.register_alias(alias.clone(), opt_n.clone());
        let alias_ty = Ty::TypeAlias(alias);

        let null_top = DPat::type_test(null_ty(), alias_ty.clone());
        let some_any = DPat::class(
            n.clone(),
            vec![DPat::wildcard(bool_ty()), DPat::wildcard(opt_n.clone())],
            n_ty.clone(),
        );
        let arms = vec![null_top, some_any];

        let report = compute_match_usefulness(&cx, &arms, alias_ty);
        assert!(
            report.missing.is_empty(),
            "expected exhaustive (null + Some(_)); got {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn testing_44_prefix_only_var_witness_comma_before_rest() {
        let arr = list_of(bool_ty());
        let witness = WitnessPat::new(
            Ctor::Slice(SliceShape::Variable {
                prefix: 2,
                suffix: 0,
            }),
            vec![
                WitnessPat::wildcard(bool_ty()),
                WitnessPat::wildcard(bool_ty()),
            ],
            arr,
        );

        assert_eq!(
            witness.render(&crate::test_heads::viewpoint()),
            "[_, _, ..]"
        );
    }

    #[test]
    fn testing_26_or_pattern_simulated_rows() {
        let cx = TestingCtx::new();
        let arr = list_of(int_ty());
        let arm = |v: i64| {
            DPat::slice(
                SliceShape::Fixed(2),
                vec![
                    DPat::type_test(int_lit(v), int_ty()),
                    DPat::wildcard(int_ty()),
                ],
                arr.clone(),
            )
        };
        let arms = vec![arm(1), arm(2), arm(3), DPat::wildcard(arr.clone())];
        let report = compute_match_usefulness(&cx, &arms, arr);
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.is_empty(),
            "all rows should be reachable, got {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn class_pair_missing_one_combo() {
        let qtn = crate::test_heads::new(Name::new("user"), vec![], Name::new("Pair"));
        let pair_ty = Ty::Class(qtn.clone(), Box::new([]));

        let arm1 = DPat::class(
            qtn.clone(),
            vec![
                DPat::type_test(bool_lit(true), bool_ty()),
                DPat::wildcard(bool_ty()),
            ],
            pair_ty.clone(),
        );
        let arm2 = DPat::class(
            qtn.clone(),
            vec![
                DPat::type_test(bool_lit(false), bool_ty()),
                DPat::type_test(bool_lit(true), bool_ty()),
            ],
            pair_ty.clone(),
        );

        struct PairCtx(DeclName);
        impl PatCtx for PairCtx {
            fn enumerate_ctors(&self, ty: &Ty) -> Vec<Ctor> {
                match ty {
                    Ty::Bool => vec![
                        Ctor::Type(Ty::Literal(Literal::Bool(true), Freshness::Regular)),
                        Ctor::Type(Ty::Literal(Literal::Bool(false), Freshness::Regular)),
                    ],
                    Ty::Class(_, args) => vec![Ctor::Class(self.0.clone(), args.clone())],
                    Ty::Literal(_, _) => vec![Ctor::Type(ty.clone())],
                    _ => vec![Ctor::NonExhaustive],
                }
            }
            fn class_field_types(&self, _q: &DeclName, _t: &Ty) -> Vec<Ty> {
                vec![Ty::Bool, Ty::Bool]
            }
            fn list_element_type(&self, ty: &Ty) -> Ty {
                ty.clone()
            }
        }

        let cx = PairCtx(qtn);
        let report = compute_match_usefulness(&cx, &[arm1, arm2], pair_ty);
        let missing_strings: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert_eq!(
            report.missing.len(),
            1,
            "expected exactly one missing case, got {:?}",
            missing_strings
        );
        assert!(
            missing_strings[0].contains("false, false"),
            "expected `false, false` in missing, got {:?}",
            missing_strings
        );
    }

    fn type_var_ty(name: &str) -> Ty {
        Ty::type_var(name)
    }

    fn projection_ty(base: Ty, iface: &str, member: &str) -> Ty {
        Ty::AssociatedTypeProjection {
            base: Box::new(base),
            interface: Box::new(baml_type::Interface::new(
                crate::test_heads::local(Name::new(iface)),
                Box::new([]),
                Box::new([]),
            )),
            member: Name::new(member),
        }
    }

    #[test]
    fn ty_ctor_identity_is_stable_for_projections_and_typevars() {
        let a = projection_ty(type_var_ty("Self"), "Iterator", "Item");
        let b = projection_ty(type_var_ty("Self"), "Iterator", "Item");
        let other = projection_ty(type_var_ty("Self"), "Iterator", "Error");
        assert_eq!(ty_ctor_identity(&a), ty_ctor_identity(&b));
        assert_ne!(ty_ctor_identity(&a), ty_ctor_identity(&other));
        assert_eq!(
            ty_ctor_identity(&type_var_ty("T")),
            ty_ctor_identity(&type_var_ty("T"))
        );
        assert_ne!(
            ty_ctor_identity(&type_var_ty("T")),
            ty_ctor_identity(&type_var_ty("U"))
        );
    }

    #[test]
    fn rigid_single_row_in_finite_column_is_possible_not_covering() {
        let cx = TestingCtx::new();
        let rigid = DPat::type_test(type_var_ty("T"), bool_ty());
        let report =
            compute_match_usefulness(&cx, &[rigid.clone(), DPat::wildcard(bool_ty())], bool_ty());
        assert!(report.missing.is_empty(), "wildcard completes the match");
        assert!(
            report.unreachable_arms.is_empty(),
            "neither the rigid row nor the wildcard is unreachable: {:?}",
            report.unreachable_arms
        );

        let report = compute_match_usefulness(&cx, &[rigid], bool_ty());
        assert!(
            !report.missing.is_empty(),
            "a rigid row alone never covers a concrete column"
        );
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn rigid_single_row_among_full_concrete_cover_is_not_unreachable() {
        let cx = TestingCtx::new();
        let arms = vec![
            DPat::type_test(type_var_ty("T"), bool_ty()),
            DPat::type_test(bool_lit(true), bool_ty()),
            DPat::type_test(bool_lit(false), bool_ty()),
        ];
        let report = compute_match_usefulness(&cx, &arms, bool_ty());
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.is_empty(),
            "unexpected unreachable arms: {:?}",
            report.unreachable_arms
        );
    }

    #[test]
    fn rigid_single_row_in_list_column_is_possible_not_covering() {
        let cx = TestingCtx::new();
        let col = list_of(Ty::String);
        let rigid = DPat::type_test(list_of(type_var_ty("T")), col.clone());
        let report = compute_match_usefulness(
            &cx,
            &[rigid.clone(), DPat::wildcard(col.clone())],
            col.clone(),
        );
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.is_empty(),
            "unexpected unreachable arms: {:?}",
            report.unreachable_arms
        );

        let report = compute_match_usefulness(&cx, &[rigid], col);
        assert!(!report.missing.is_empty());
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn class_ctor_args_are_identity_relevant() {
        let mut cx = TestingCtx::new();
        let box_q = qtn("Box");
        cx.register(box_q.clone(), vec![int_ty()]);
        let box_int = Ty::Class(box_q.clone(), Box::new([int_ty()]));
        let box_t = Ty::Class(box_q.clone(), Box::new([type_var_ty("T")]));

        let rigid_row = DPat::class_inst(
            box_q.clone(),
            Box::new([type_var_ty("T")]),
            vec![DPat::wildcard(int_ty())],
            box_int.clone(),
        );
        let report = compute_match_usefulness(
            &cx,
            &[rigid_row.clone(), DPat::wildcard(box_int.clone())],
            box_int.clone(),
        );
        assert!(report.missing.is_empty());
        assert!(
            report.unreachable_arms.is_empty(),
            "unexpected unreachable arms: {:?}",
            report.unreachable_arms
        );

        let report = compute_match_usefulness(&cx, &[rigid_row], box_int);
        assert!(
            !report.missing.is_empty(),
            "an arg-mismatched class row never covers a concrete column"
        );
        assert!(report.unreachable_arms.is_empty());

        let reflexive_row = DPat::class_inst(
            box_q.clone(),
            Box::new([type_var_ty("T")]),
            vec![DPat::wildcard(int_ty())],
            box_t.clone(),
        );
        let report = compute_match_usefulness(&cx, &[reflexive_row], box_t);
        assert!(
            report.missing.is_empty(),
            "identical rigid args cover reflexively: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn rigid_class_branch_does_not_manufacture_witnesses() {
        let mut cx = TestingCtx::new();
        let box_q = qtn("Box");
        cx.register(box_q.clone(), vec![int_ty()]);
        let box_int = Ty::Class(box_q.clone(), Box::new([int_ty()]));

        let rigid_refutable = DPat::class_inst(
            box_q.clone(),
            Box::new([type_var_ty("T")]),
            vec![DPat::type_test(int_lit(1), int_ty())],
            box_int.clone(),
        );
        let concrete_cover = DPat::class_inst(
            box_q.clone(),
            Box::new([int_ty()]),
            vec![DPat::wildcard(int_ty())],
            box_int.clone(),
        );
        let report = compute_match_usefulness(
            &cx,
            &[rigid_refutable.clone(), concrete_cover],
            box_int.clone(),
        );
        assert!(
            report.missing.is_empty(),
            "the concrete arm covers everything; false witnesses: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(
            report.unreachable_arms.is_empty(),
            "the rigid arm stays reachable through its own branch: {:?}",
            report.unreachable_arms
        );

        let report = compute_match_usefulness(&cx, &[rigid_refutable], box_int);
        let missing: Vec<String> = report
            .missing
            .iter()
            .map(|w| w.render(&crate::test_heads::viewpoint()))
            .collect();
        assert_eq!(missing.len(), 1, "one witness, reported once: {missing:?}");
        assert!(report.unreachable_arms.is_empty());
    }

    #[test]
    fn rigid_single_head_in_list_column_does_not_manufacture_witnesses() {
        let mut cx = TestingCtx::new();
        let holder_q = qtn("Holder");
        let strings = list_of(Ty::String);
        cx.register(holder_q.clone(), vec![strings.clone(), int_ty()]);
        let holder = Ty::Class(holder_q.clone(), Box::new([]));

        let rigid_row = DPat::class(
            holder_q.clone(),
            vec![
                DPat::type_test(list_of(type_var_ty("T")), strings.clone()),
                DPat::type_test(int_lit(1), int_ty()),
            ],
            holder.clone(),
        );
        let cover_row = DPat::class(
            holder_q.clone(),
            vec![
                DPat::slice(
                    SliceShape::Variable {
                        prefix: 0,
                        suffix: 0,
                    },
                    vec![],
                    strings.clone(),
                ),
                DPat::wildcard(int_ty()),
            ],
            holder.clone(),
        );
        let report = compute_match_usefulness(&cx, &[rigid_row, cover_row], holder);
        assert!(
            report.missing.is_empty(),
            "the slice arm covers everything; false witnesses: {:?}",
            report
                .missing
                .iter()
                .map(|w| w.render(&crate::test_heads::viewpoint()))
                .collect::<Vec<_>>()
        );
        assert!(
            report.unreachable_arms.is_empty(),
            "the rigid arm stays reachable through its own branch: {:?}",
            report.unreachable_arms
        );
    }
}
