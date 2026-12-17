//! The sizes of types, as rustc laid them out for the port's own target.

use charon_lib::ast::layout_guarantees::SizeExprKind;
use charon_lib::ast::{
    ConstantExpr, ConstantExprKind, IntTy, IntegerTy, ScalarTy, Ty, TyKind, UIntTy,
};

use crate::cx::{Adt, Cx};

const POINTER: i128 = 8;

impl Cx<'_> {
    /// `size_of::<t>()`, or `align_of` when not `size`.
    pub(crate) fn size_of(&self, t: &Ty, size: bool) -> Option<i128> {
        let r = match t.kind() {
            TyKind::Scalar(s) => return scalar(*s),
            TyKind::Ref(_, of, _) if size => return self.pointer_to(of),
            TyKind::Ref(..) => return Some(POINTER),
            TyKind::Adt(r) => r,
            _ => return None,
        };
        let arg = || r.generics.types.iter().next();
        match self.adt(r) {
            Adt::Box | Adt::Shared if size => return self.pointer_to(arg()?),
            Adt::Box | Adt::Shared => return Some(POINTER),
            Adt::Vec | Adt::String => return Some(if size { 3 * POINTER } else { POINTER }),
            // A pointer is never null.
            Adt::Option if is_pointer(self, arg()?) => return self.size_of(arg()?, size),
            Adt::Tuple => {
                let fields = r.generics.types.iter();
                let fields =
                    fields.map(|t| Some((self.size_of(t, true)?, self.size_of(t, false)?)));
                let fields = fields.collect::<Option<Vec<_>>>()?;
                // Ordered by alignment, they leave no room between them.
                let align = fields.iter().map(|f| f.1).max().unwrap_or(1);
                let of_all: i128 = fields.iter().map(|f| f.0).sum();
                return Some(if size {
                    (of_all + align - 1) / align * align
                } else {
                    align
                });
            }
            _ => {}
        }
        let words = match self.item_key(r.id).as_str() {
            // A table of four words and the two keys of its hasher.
            "std::collections::hash::map::HashMap" | "std::collections::hash::set::HashSet" => 6,
            // The root, its height and the length.
            "alloc::collections::btree::map::BTreeMap"
            | "alloc::collections::btree::set::BTreeSet" => 3,
            _ => 0,
        };
        if words > 0 {
            return Some(if size { words * POINTER } else { POINTER });
        }
        let d = self.k.type_decls.get(r.id)?;
        let layouts = if r.generics.is_empty() {
            &d.layout
        } else {
            d.monomorphic_layouts.get(r.generics.as_ref())?
        };
        let layout = layouts.values().next()?;
        let of = if size { &layout.size } else { &layout.align };
        match of.chosen.as_ref()?.kind() {
            SizeExprKind::Constant(c) => number(c),
            _ => None,
        }
    }

    /// The size of a pointer to a `t`, if it is known whether `t` is sized.
    fn pointer_to(&self, t: &Ty) -> Option<i128> {
        let is_wide = match t.kind() {
            TyKind::Slice(..) | TyKind::DynTrait(_) => true,
            TyKind::Adt(r) => self.adt(r) == Adt::Str,
            _ => false,
        };
        if is_wide {
            return Some(2 * POINTER);
        }
        self.size_of(t, true).map(|_| POINTER)
    }
}

fn is_pointer(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(..) => true,
        TyKind::Adt(r) => matches!(cx.adt(r), Adt::Box | Adt::Shared | Adt::Vec | Adt::String),
        _ => false,
    }
}

/// A number written out.
pub(crate) fn number(c: &ConstantExpr) -> Option<i128> {
    match &c.kind {
        ConstantExprKind::Integer(n) => n.as_uint()?.try_into().ok(),
        _ => None,
    }
}

fn scalar(s: ScalarTy) -> Option<i128> {
    Some(match s {
        ScalarTy::Bool => 1,
        ScalarTy::Char => 4,
        ScalarTy::Integer(IntegerTy::Unsigned(u)) => match u {
            UIntTy::U8 => 1,
            UIntTy::U16 => 2,
            UIntTy::U32 => 4,
            UIntTy::U64 | UIntTy::Usize => 8,
            UIntTy::U128 => 16,
        },
        ScalarTy::Integer(IntegerTy::Signed(i)) => match i {
            IntTy::I8 => 1,
            IntTy::I16 => 2,
            IntTy::I32 => 4,
            IntTy::I64 | IntTy::Isize => 8,
            IntTy::I128 => 16,
        },
        ScalarTy::Float(_) => return None,
    })
}
