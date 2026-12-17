//! `core::fmt`'s runtime types. rustc encodes a `format_args!` call as a
//! byte template plus an array of `rt::Argument`s, each a type-erased value
//! and function pointer pair read through raw pointers. Here `Arguments` is
//! a class holding the template bytes and the argument array, and an
//! `Argument` holds a closure that formats its value; the leaves in
//! `leaf.rs` build them and `core::fmt::write` interprets the template.

use super::repr::{Mapped, unreachable_stmt};
use super::{Ctx, Result};
use crate::baml_codegen::{Expr as E, Item, Ty as B};
use rustc_middle::mir::{ConstValue, interpret::{Scalar, alloc_range}};
use rustc_middle::ty::{self, Ty};
use rustc_span::Symbol;

const ARGUMENTS: &str = "Fmt__Arguments";
const ARGUMENT: &str = "Fmt__Argument";

/// `template[start..start + len]` holds the template, or the whole string
/// when `literal` (`Arguments::from_str`).
pub const ARGUMENTS_FIELDS: [&str; 5] = ["template", "start", "len", "literal", "args"];
/// `fmt` formats the value; `count` is the value of a count argument.
pub const ARGUMENT_FIELDS: [&str; 2] = ["fmt", "count"];

impl<'tcx> Ctx<'tcx> {
    /// `&mut Formatter<'_>` and `fmt::Result`, from `Display::fmt`'s
    /// signature (every formatting trait's `fmt` has the same one).
    pub fn fmt_types(&self) -> Result<(Ty<'tcx>, Ty<'tcx>)> {
        let tcx = self.tcx;
        let display = tcx.get_diagnostic_item(Symbol::intern("Display")).ok_or("no `Display` trait")?;
        let fmt = tcx
            .associated_item_def_ids(display)
            .iter()
            .copied()
            .find(|&id| tcx.item_name(id).as_str() == "fmt")
            .ok_or("no `Display::fmt`")?;
        let sig = tcx.instantiate_bound_regions_with_erased(tcx.fn_sig(fmt).instantiate_identity().skip_normalization());
        Ok((sig.inputs()[1], sig.output()))
    }

    pub fn arguments_class(&mut self) -> Result<String> {
        self.fmt_class(ARGUMENTS, |cx| {
            let argument = cx.argument_class()?;
            Ok(vec![
                B::Array(Box::new(B::Int)),
                B::Int,
                B::Int,
                B::Bool,
                B::Array(Box::new(B::Named(argument))),
            ])
        }, &ARGUMENTS_FIELDS)
    }

    pub fn argument_class(&mut self) -> Result<String> {
        self.fmt_class(ARGUMENT, |cx| {
            let (formatter, result) = cx.fmt_types()?;
            Ok(vec![B::Function(vec![cx.ty(formatter)?], Box::new(cx.ty(result)?)), B::Int])
        }, &ARGUMENT_FIELDS)
    }

    /// Declares class `name` once; its field types may refer back to it.
    fn fmt_class(
        &mut self,
        name: &str,
        tys: impl FnOnce(&mut Self) -> Result<Vec<B>>,
        fields: &[&str],
    ) -> Result<String> {
        if !self.decls.contains_key(name) {
            self.decls.insert(name.into(), Item::Comment(String::new()));
            let tys = tys(self).inspect_err(|_| {
                self.decls.remove(name);
            })?;
            let fields = fields.iter().map(|f| f.to_string()).zip(tys).collect();
            self.decls.insert(name.into(), Item::Class(name.into(), fields));
        }
        Ok(name.into())
    }

    pub fn arguments(&mut self, template: E, start: E, len: E, literal: bool, args: E) -> Result<E> {
        let class = self.arguments_class()?;
        let values = [template, start, len, E::Bool(literal), args];
        Ok(E::Construct(class, ARGUMENTS_FIELDS.iter().map(|f| f.to_string()).zip(values).collect()))
    }

    pub fn argument(&mut self, fmt: E, count: E) -> Result<E> {
        let class = self.argument_class()?;
        Ok(E::Construct(class, ARGUMENT_FIELDS.iter().map(|f| f.to_string()).zip([fmt, count]).collect()))
    }

    /// An argument that is a count, never formatted.
    pub fn count_argument(&mut self, count: E) -> Result<E> {
        let (formatter, result) = self.fmt_types()?;
        let fmt = E::Lambda(
            vec![("f".into(), self.ty(formatter)?)],
            self.ty(result)?,
            vec![unreachable_stmt("formatted a count argument")],
        );
        self.argument(fmt, count)
    }

    pub fn argument_placeholder(&mut self) -> Result<E> {
        self.count_argument(E::Integer(0))
    }

    /// A constant `Arguments`: only `Arguments::from_str` is `const`, so it
    /// is the literal form, a string pointer and `len << 1 | 1`.
    pub fn arguments_const(&mut self, value: ConstValue, t: Ty<'tcx>) -> Result<E> {
        debug_assert!(matches!(self.mapped(t), Some(Mapped::Arguments)));
        let ConstValue::Indirect { alloc_id, offset } = value else {
            return self.error(format!("constant of `{t}`"));
        };
        let Some(holder) = self.allocation(alloc_id) else {
            return self.error(format!("constant of `{t}`"));
        };
        let size = self.tcx.data_layout.pointer_size();
        let read = |at, provenance| holder.inner().read_scalar(&self.tcx, alloc_range(at, size), provenance).ok();
        let (Some(Scalar::Ptr(template, _)), Some(Scalar::Int(bits))) = (read(offset, true), read(offset + size, false))
        else {
            return self.error("`Arguments` constant with placeholders");
        };
        let bits = bits.to_bits_unchecked();
        if bits & 1 == 0 {
            return self.error("`Arguments` constant with placeholders");
        }
        let (provenance, start) = template.prov_and_relative_offset();
        let Some(target) = self.allocation(provenance.alloc_id()) else {
            return self.error("`Arguments` constant outside memory");
        };
        let range = alloc_range(start, rustc_abi::Size::from_bytes(bits >> 1));
        let bytes = target
            .inner()
            .get_bytes_strip_provenance(&self.tcx, range)
            .map_err(|_| "`Arguments` constant bytes".to_string())?;
        let len = bytes.len() as u128;
        let bytes = E::Array(bytes.iter().map(|&b| E::Integer(u128::from(b))).collect());
        self.arguments(bytes, E::Integer(0), E::Integer(len), true, E::Array(vec![]))
    }

    /// Whether `t` is a `fmt::Arguments`, whose constants `arguments_const`
    /// reads.
    pub fn is_arguments(&self, t: Ty<'tcx>) -> bool {
        matches!(t.kind(), ty::Adt(..)) && matches!(self.mapped(t), Some(Mapped::Arguments))
    }
}
