//! Leaf functions: the std functions that see inside a mapped type
//! (`repr::Mapped`) or move values through raw pointers, written in BAML
//! terms because their Rust bodies are pointer arithmetic. Every other
//! function, std included, is lowered from its MIR. A trait method of a
//! mapped type without a leaf runs the trait's provided body instead, which
//! reaches the type only through other methods.
//!
//! The table is keyed by `key`: the crate-qualified definition path, with
//! impl methods named `Type::method` or `<Type as Trait>::method`.

use super::body::{params, signature};
use super::repr::{Mapped, Pointer, panic, unreachable_stmt};
use super::{Ctx, Result};
use crate::baml_codegen::{Body, Expr as E, Function, Stmt as S, Ty as B};
use rustc_abi::{FieldIdx, VariantIdx};
use rustc_middle::mir::{self, visit::{PlaceContext, Visitor}};
use rustc_middle::ty::{self, Instance, InstanceKind, ShimKind, Ty};
use rustc_span::def_id::DefId;

pub enum Leaf<'tcx> {
    Function(Result<Function>),
    /// Lower this instance's MIR instead.
    Body(Instance<'tcx>),
}

type Build<'tcx> = for<'a> fn(&mut Lx<'a, 'tcx>) -> Result<Vec<S>>;

#[path = "collections.rs"]
mod collections;

fn leaf<'tcx>(key: &str) -> Option<Build<'tcx>> {
    if let Some(build) = collections::leaf(key) {
        return Some(build);
    }
    Some(match key {
        "alloc::vec::Vec::new" => |lx| lx.empty_array(),
        "alloc::vec::Vec::new_in" => |lx| lx.empty_array(),
        "alloc::vec::Vec::with_capacity" => |lx| lx.empty_array(),
        "alloc::vec::Vec::with_capacity_in" => |lx| lx.empty_array(),
        "<alloc::vec::Vec as core::default::Default>::default" => |lx| lx.empty_array(),
        "alloc::vec::Vec::push" => |lx| lx.vec_push(),
        "alloc::vec::Vec::pop" => |lx| lx.vec_pop(),
        "alloc::vec::Vec::len" => |lx| lx.vec_len(),
        "alloc::vec::Vec::capacity" => |lx| lx.vec_len(),
        "alloc::vec::Vec::is_empty" => |lx| lx.vec_is_empty(),
        "alloc::vec::Vec::clear" => |lx| lx.vec_clear(),
        "alloc::vec::Vec::truncate" => |lx| lx.vec_truncate(),
        "alloc::vec::Vec::insert" => |lx| lx.vec_insert(),
        "alloc::vec::Vec::remove" => |lx| lx.vec_remove(),
        "alloc::vec::Vec::swap_remove" => |lx| lx.vec_swap_remove(),
        "alloc::vec::Vec::reserve" => |lx| lx.nothing(),
        "alloc::vec::Vec::reserve_exact" => |lx| lx.nothing(),
        "alloc::vec::Vec::shrink_to_fit" => |lx| lx.nothing(),
        "alloc::vec::Vec::shrink_to" => |lx| lx.nothing(),
        "<alloc::vec::Vec as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "alloc::vec::Vec::as_slice" => |lx| lx.vec_view(),
        "alloc::vec::Vec::as_mut_slice" => |lx| lx.vec_view(),
        "alloc::vec::Vec::into_boxed_slice" => |lx| lx.vec_view(),
        "<alloc::vec::Vec as core::ops::deref::Deref>::deref" => |lx| lx.vec_view(),
        "<alloc::vec::Vec as core::ops::deref::DerefMut>::deref_mut" => |lx| lx.vec_view(),
        "<alloc::vec::Vec as core::iter::traits::collect::IntoIterator>::into_iter" => |lx| lx.vec_view(),
        "alloc::vec::Vec::extend_from_slice" => |lx| lx.vec_extend_from_slice(),
        "<alloc::vec::Vec as core::clone::Clone>::clone" => |lx| lx.vec_clone(),
        "<alloc::vec::Vec as core::iter::traits::collect::Extend>::extend" => |lx| lx.vec_extend(),
        "<alloc::vec::Vec as core::iter::traits::collect::FromIterator>::from_iter" => |lx| lx.vec_from_iter(),
        "[T]::to_vec" => |lx| lx.slice_to_vec(),
        "<alloc::sync::Arc as alloc::sync::ArcFromSlice>::from_slice"
        | "<alloc::rc::Rc as alloc::rc::RcFromSlice>::from_slice"
        | "<alloc::sync::Arc as core::convert::From<&str>>::from"
        | "<alloc::rc::Rc as core::convert::From<&str>>::from" => |lx| lx.shared_from_slice(),
        "<alloc::sync::Arc as core::convert::From<alloc::string::String>>::from"
        | "<alloc::rc::Rc as core::convert::From<alloc::string::String>>::from" => |lx| lx.shared_from_string(),
        "alloc::boxed::Box::clone_from_ref" | "alloc::boxed::Box::clone_from_ref_in" => |lx| lx.box_from_slice(),
        "[T]::to_vec_in" => |lx| lx.slice_to_vec(),
        "[T]::copy_from_slice" => |lx| lx.slice_copy_from(),
        "[T]::clone_from_slice" => |lx| lx.slice_copy_from(),
        "[T]::swap" => |lx| lx.slice_swap(),
        "[T]::reverse" => |lx| lx.slice_reverse(),
        "<T as core::slice::cmp::SliceOrd>::compare" => |lx| lx.slice_compare(),
        "core::str::validations::run_utf8_validation" => |lx| lx.utf8_validation(),
        "core::slice::sort::stable::sort" => |lx| lx.merge_sort(),
        // Any order is a correct unstable sort, so a stable one is too.
        "core::slice::sort::unstable::sort" => |lx| lx.merge_sort(),
        "[T]::split_at_unchecked" => |lx| lx.slice_split_at(),
        "[T]::split_at_mut_unchecked" => |lx| lx.slice_split_at(),
        "alloc::vec::from_elem" => |lx| lx.vec_from_elem(),
        "<[T] as core::cmp::PartialEq>::eq" => |lx| lx.slice_equal(),
        "alloc::string::String::push" => |lx| lx.string_push(),
        "core::char::methods::encode_utf8_raw" => |lx| lx.encode_utf8_raw(),
        // Freeing an allocation is the collector's job: the weak count
        // only decides when to.
        "<alloc::rc::Weak as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "<alloc::sync::Weak as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "*const T::is_null" => |lx| lx.never(),
        "*mut T::is_null" => |lx| lx.never(),
        "core::slice::index::get_offset_len_noubcheck" => |lx| lx.subslice(),
        "core::slice::index::get_offset_len_mut_noubcheck" => |lx| lx.subslice(),
        "core::slice::iter::Iter::new" => |lx| lx.cursor_copy(),
        "core::slice::iter::IterMut::new" => |lx| lx.cursor_copy(),
        "core::slice::iter::Iter::as_slice" => |lx| lx.cursor_copy(),
        "core::slice::iter::Iter::make_slice" => |lx| lx.cursor_copy(),
        "core::slice::iter::IterMut::as_slice" => |lx| lx.cursor_copy(),
        "core::slice::iter::IterMut::as_mut_slice" => |lx| lx.cursor_copy(),
        "core::slice::iter::IterMut::into_slice" => |lx| lx.cursor_copy(),
        "core::slice::iter::IterMut::make_slice" => |lx| lx.cursor_copy(),
        "alloc::vec::into_iter::IntoIter::as_slice" => |lx| lx.cursor_copy(),
        "alloc::vec::into_iter::IntoIter::as_mut_slice" => |lx| lx.cursor_copy(),
        "<core::slice::iter::Iter as core::clone::Clone>::clone" => |lx| lx.cursor_copy(),
        "<alloc::vec::into_iter::IntoIter as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "<alloc::vec::drain::Drain as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "alloc::vec::Vec::splice" => |lx| lx.vec_splice(),
        "<alloc::vec::splice::Splice as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "<alloc::vec::drain::Drain as core::iter::traits::iterator::Iterator>::next" => |lx| lx.cursor_next(),
        "<alloc::vec::drain::Drain as core::iter::traits::double_ended::DoubleEndedIterator>::next_back" => |lx| lx.cursor_next_back(),
        "<alloc::vec::drain::Drain as core::iter::traits::iterator::Iterator>::size_hint" => |lx| lx.cursor_size_hint(),
        "alloc::vec::Vec::drain" => |lx| lx.vec_drain(),
        "alloc::vec::Vec::retain" => |lx| lx.vec_retain(false),
        "alloc::vec::Vec::retain_mut" => |lx| lx.vec_retain(true),
        "alloc::vec::Vec::dedup_by" => |lx| lx.vec_dedup_by(),
        "alloc::vec::Vec::append" => |lx| lx.vec_append(),
        "alloc::vec::Vec::resize" => |lx| lx.vec_resize(),
        "[T]::repeat" => |lx| lx.slice_repeat(),
        "<core::slice::iter::Iter as core::iter::traits::iterator::Iterator>::next" => |lx| lx.cursor_next(),
        "<core::slice::iter::IterMut as core::iter::traits::iterator::Iterator>::next" => |lx| lx.cursor_next(),
        "<alloc::vec::into_iter::IntoIter as core::iter::traits::iterator::Iterator>::next" => |lx| lx.cursor_next(),
        "<core::slice::iter::Iter as core::iter::traits::double_ended::DoubleEndedIterator>::next_back" => |lx| lx.cursor_next_back(),
        "<core::slice::iter::IterMut as core::iter::traits::double_ended::DoubleEndedIterator>::next_back" => |lx| lx.cursor_next_back(),
        "<alloc::vec::into_iter::IntoIter as core::iter::traits::double_ended::DoubleEndedIterator>::next_back" => |lx| lx.cursor_next_back(),
        "<core::slice::iter::Iter as core::iter::traits::iterator::Iterator>::size_hint" => |lx| lx.cursor_size_hint(),
        "<core::slice::iter::IterMut as core::iter::traits::iterator::Iterator>::size_hint" => |lx| lx.cursor_size_hint(),
        "<alloc::vec::into_iter::IntoIter as core::iter::traits::iterator::Iterator>::size_hint" => |lx| lx.cursor_size_hint(),
        "<core::slice::iter::Iter as core::iter::traits::iterator::Iterator>::count" => |lx| lx.cursor_len(),
        "<core::slice::iter::IterMut as core::iter::traits::iterator::Iterator>::count" => |lx| lx.cursor_len(),
        "<alloc::vec::into_iter::IntoIter as core::iter::traits::iterator::Iterator>::count" => |lx| lx.cursor_len(),
        "<core::slice::iter::Iter as core::iter::traits::exact_size::ExactSizeIterator>::len" => |lx| lx.cursor_len(),
        "<core::slice::iter::IterMut as core::iter::traits::exact_size::ExactSizeIterator>::len" => |lx| lx.cursor_len(),
        "<alloc::vec::into_iter::IntoIter as core::iter::traits::exact_size::ExactSizeIterator>::len" => |lx| lx.cursor_len(),
        "<core::slice::iter::Iter as core::iter::traits::iterator::Iterator>::__iterator_get_unchecked" => |lx| lx.cursor_get(),
        "<core::slice::iter::IterMut as core::iter::traits::iterator::Iterator>::__iterator_get_unchecked" => |lx| lx.cursor_get(),
        "<alloc::vec::into_iter::IntoIter as core::iter::traits::iterator::Iterator>::__iterator_get_unchecked" => |lx| lx.cursor_get(),
        "alloc::boxed::Box::new" => |lx| lx.box_new(),
        "alloc::boxed::Box::new_uninit" => |lx| lx.box_new_uninit(),
        "alloc::boxed::box_assume_init_into_vec_unsafe" => |lx| lx.box_into_vec(),
        "<alloc::boxed::Box as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "<alloc::boxed::Box as core::clone::Clone>::clone" => |lx| lx.box_clone(),
        "core::fmt::Arguments::new" => |lx| lx.arguments_new(),
        "core::fmt::Arguments::from_str" => |lx| lx.arguments_from_str(),
        "core::fmt::Arguments::as_str" => |lx| lx.arguments_as_str(),
        // Only an optimization hint: `None` takes the general path.
        "core::fmt::Arguments::as_statically_known_str" => |lx| lx.none(),
        "core::fmt::Arguments::estimated_capacity" => |lx| lx.arguments_capacity(),
        "core::fmt::rt::Argument::new_display" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_debug" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_debug_noop" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_octal" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_lower_hex" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_upper_hex" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_pointer" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_binary" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_lower_exp" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::new_upper_exp" => |lx| lx.argument_new(),
        "core::fmt::rt::Argument::from_usize" => |lx| lx.argument_count(),
        "core::fmt::write" => |lx| lx.fmt_write(),
        "core::panicking::panic_nounwind_fmt" => |lx| lx.panic_fmt(),
        "<core::ops::range::Range as core::slice::index::SliceIndex>::get_unchecked" => |lx| lx.range_view(),
        "<core::ops::range::Range as core::slice::index::SliceIndex>::get_unchecked_mut" => |lx| lx.range_view(),
        "<core::range::Range as core::slice::index::SliceIndex>::get_unchecked" => |lx| lx.range_view(),
        "<core::range::Range as core::slice::index::SliceIndex>::get_unchecked_mut" => |lx| lx.range_view(),
        "core::io::error::repr::Repr::new_custom" => |lx| lx.encode_variant("Custom"),
        "core::io::error::repr::Repr::new_os" => |lx| lx.encode_variant("Os"),
        "core::io::error::repr::Repr::new_simple" => |lx| lx.encode_variant("Simple"),
        "core::io::error::repr::Repr::new_simple_message" => |lx| lx.encode_variant("SimpleMessage"),
        "core::io::error::repr::Repr::into_data" => |_| Ok(vec![S::Return(arg(0))]),
        "core::io::error::repr::Repr::data" => |lx| lx.io_repr_data(false),
        "core::io::error::repr::Repr::data_mut" => |lx| lx.io_repr_data(true),
        "<core::io::error::repr::Repr as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "core::io::error::os_functions::set_functions" => |lx| lx.set_os_functions(),
        "std::sys::sync::once::queue::Once::new" => |lx| lx.once_new(super::sync::INCOMPLETE),
        "std::sys::sync::once::queue::Once::new_complete" => |lx| lx.once_new(super::sync::COMPLETE),
        "std::sys::sync::once::queue::Once::is_completed" => |lx| lx.once_is_completed(),
        "std::sys::sync::once::queue::Once::state" => |lx| lx.once_state(),
        "std::sys::sync::once::queue::Once::set_state" => |lx| lx.once_set_state(),
        "std::sys::sync::once::queue::Once::wait" => |lx| lx.once_wait(),
        "std::sys::sync::once::queue::Once::call" => |lx| lx.once_call(),
        "std::sys::sync::once::futex::Once::new" => |lx| lx.once_new(super::sync::INCOMPLETE),
        "std::sys::sync::once::futex::Once::new_complete" => |lx| lx.once_new(super::sync::COMPLETE),
        "std::sys::sync::once::futex::Once::is_completed" => |lx| lx.once_is_completed(),
        "std::sys::sync::once::futex::Once::state" => |lx| lx.once_state(),
        "std::sys::sync::once::futex::Once::set_state" => |lx| lx.once_set_state(),
        "std::sys::sync::once::futex::Once::wait" => |lx| lx.once_wait(),
        "std::sys::sync::once::futex::Once::call" => |lx| lx.once_call(),
        "core::str::traits::check_range" => |lx| lx.str_check_range(),
        "core::slice::memchr::memchr" => |lx| lx.memchr(false),
        "core::slice::memchr::memrchr" => |lx| lx.memchr(true),
        "memchr::memchr::memchr" | "memchr::memchr::memchr2" | "memchr::memchr::memchr3" => |lx| lx.memchr(false),
        "memchr::memchr::memrchr" | "memchr::memchr::memrchr2" | "memchr::memchr::memrchr3" => |lx| lx.memchr(true),
        // `<[ascii::Char]>::as_str`, the only `as_str` of a slice.
        "[T]::as_str" => |lx| lx.ascii_as_str(),
        "alloc::str::join_generic_copy" => |lx| lx.join(),
        "alloc::str::convert_while_ascii" => |lx| lx.convert_while_ascii(),
        "core::panicking::panic_fmt" => |lx| lx.panic_fmt(),
        "core::str::count::count_chars" => |lx| lx.count_chars(),
        "u8::_fmt" => |lx| lx.decimal(),
        "u16::_fmt" => |lx| lx.decimal(),
        "u32::_fmt" => |lx| lx.decimal(),
        "u64::_fmt" => |lx| lx.decimal(),
        "usize::_fmt" => |lx| lx.decimal(),
        "core::mem::replace" => |lx| lx.mem_replace(),
        "core::mem::swap" => |lx| lx.mem_swap(),
        "core::ptr::read" => |lx| lx.ptr_read(),
        "core::ptr::write" => |lx| lx.ptr_write(),
        _ => return None,
    })
}

pub fn lower<'tcx>(cx: &mut Ctx<'tcx>, instance: Instance<'tcx>, name: &str) -> Leaf<'tcx> {
    let build = match instance.def {
        InstanceKind::Shim(ShimKind::DropGlue(_, Some(t))) if cx.mapped(t).is_some() => {
            (|lx| lx.nothing()) as Build<'tcx>
        }
        InstanceKind::Shim(ShimKind::DropGlue(_, Some(t))) if matches!(t.kind(), ty::Dynamic(..)) => {
            (|lx| lx.drop_object()) as Build<'tcx>
        }
        // A tuple struct or variant constructor used as a function: other
        // crates' have no MIR.
        InstanceKind::Item(id) if matches!(cx.tcx.def_kind(id), crate::hir::def::DefKind::Ctor(..)) => {
            (|lx| lx.constructor()) as Build<'tcx>
        }
        InstanceKind::Item(id) => {
            let key = key(cx, id);
            match generic_key(cx, id).as_deref().and_then(leaf).or_else(|| leaf(&key)) {
                Some(build) => build,
                None => return provided(cx, instance, id, key),
            }
        }
        _ => return Leaf::Body(instance),
    };
    Leaf::Function(function(cx, instance, name, build))
}

/// A method of a mapped type without a leaf. Its own body if that never
/// looks inside the type; else, for a trait method, the trait's provided
/// body, which reaches the type only through other methods.
fn provided<'tcx>(cx: &mut Ctx<'tcx>, instance: Instance<'tcx>, id: DefId, key: String) -> Leaf<'tcx> {
    let tcx = cx.tcx;
    let Some(impl_id) = tcx.impl_of_assoc(id) else {
        return Leaf::Body(instance);
    };
    let self_ty = tcx.type_of(impl_id).instantiate_identity().skip_normalization();
    if cx.mapped(self_ty).is_none() || !tcx.is_mir_available(id) || !touches_internals(cx, tcx.instance_mir(instance.def)) {
        return Leaf::Body(instance);
    }
    if let Some(trait_item) = tcx.trait_item_of(id)
        && tcx.defaultness(trait_item).has_value()
    {
        let trait_ref = tcx.impl_trait_ref(impl_id).instantiate(tcx, instance.args).skip_normalization();
        let args = instance.args.rebase_onto(tcx, impl_id, trait_ref.args);
        return Leaf::Body(Instance::new_raw(trait_item, args));
    }
    Leaf::Function(Err(format!("no leaf for `{key}`")))
}

/// Whether `body` reads a field of a mapped type or builds one.
fn touches_internals<'tcx>(cx: &Ctx<'tcx>, body: &mir::Body<'tcx>) -> bool {
    struct Scan<'a, 'tcx> {
        cx: &'a Ctx<'tcx>,
        body: &'a mir::Body<'tcx>,
        found: bool,
    }
    impl<'tcx> Visitor<'tcx> for Scan<'_, 'tcx> {
        fn visit_place(&mut self, place: &mir::Place<'tcx>, _: PlaceContext, _: mir::Location) {
            for (base, elem) in place.iter_projections() {
                if matches!(elem, mir::ProjectionElem::Field(..))
                    && self.cx.mapped(base.ty(self.body, self.cx.tcx).ty).is_some()
                {
                    self.found = true;
                }
            }
        }

        fn visit_rvalue(&mut self, rvalue: &mir::Rvalue<'tcx>, location: mir::Location) {
            if let mir::Rvalue::Aggregate(kind, _) = rvalue
                && let mir::AggregateKind::Adt(..) = **kind
                && self.cx.mapped(rvalue.ty(self.body, self.cx.tcx)).is_some()
            {
                self.found = true;
            }
            self.super_rvalue(rvalue, location);
        }
    }
    let mut scan = Scan { cx, body, found: false };
    scan.visit_body(body);
    scan.found
}

pub fn key(cx: &Ctx<'_>, id: DefId) -> String {
    let tcx = cx.tcx;
    let Some(impl_id) = tcx.impl_of_assoc(id) else {
        return cx.path_key(id);
    };
    let owner = type_key(cx, tcx.type_of(impl_id).instantiate_identity().skip_normalization());
    let method = tcx.item_name(id);
    match tcx.impl_opt_trait_ref(impl_id) {
        Some(trait_ref) => {
            let trait_id = trait_ref.skip_binder().def_id;
            format!("<{owner} as {}>::{method}", cx.path_key(trait_id))
        }
        None => format!("{owner}::{method}"),
    }
}

/// `key` with the trait's type arguments, for the impls of one generic
/// trait (`From<&str>`, `From<String>`) that a type's leaves tell apart:
/// `<alloc::sync::Arc as core::convert::From<&str>>::from`.
fn generic_key(cx: &Ctx<'_>, id: DefId) -> Option<String> {
    let tcx = cx.tcx;
    let impl_id = tcx.impl_of_assoc(id)?;
    let trait_ref = tcx.impl_opt_trait_ref(impl_id)?.skip_binder();
    let args: Vec<_> = trait_ref.args.types().skip(1).map(|t| type_key(cx, t)).collect();
    if args.is_empty() {
        return None;
    }
    let owner = type_key(cx, tcx.type_of(impl_id).instantiate_identity().skip_normalization());
    let path = cx.path_key(trait_ref.def_id);
    Some(format!("<{owner} as {path}<{}>>::{}", args.join(", "), tcx.item_name(id)))
}

fn type_key(cx: &Ctx<'_>, t: Ty<'_>) -> String {
    match t.kind() {
        ty::Adt(def, _) => cx.path_key(def.did()),
        ty::Slice(_) => "[T]".into(),
        ty::Str => "str".into(),
        ty::Param(_) => "T".into(),
        ty::Ref(_, inner, _) => format!("&{}", type_key(cx, *inner)),
        _ => t.to_string(),
    }
}

fn function<'tcx>(cx: &mut Ctx<'tcx>, instance: Instance<'tcx>, name: &str, build: Build<'tcx>) -> Result<Function> {
    let (inputs, output) = signature(cx, instance)?;
    let params = params(cx, &inputs)?;
    let result = cx.ty(output)?;
    let mut lx = Lx { cx, instance, inputs, output, temps: 0 };
    let mut body = build(&mut lx)?;
    if lx.cx.is_zst(output) {
        body.push(S::Return(E::Null));
    }
    Ok(Function { name: name.to_string(), params, result, body: Body::Block(body) })
}

struct Lx<'a, 'tcx> {
    cx: &'a mut Ctx<'tcx>,
    instance: Instance<'tcx>,
    inputs: Vec<Ty<'tcx>>,
    output: Ty<'tcx>,
    temps: usize,
}

fn arg(i: usize) -> E {
    E::var(format!("a{i}"))
}

fn view_elem(view: &E, i: E) -> E {
    view.clone().field("base").index(view.clone().field("start").binary("+", i))
}

fn increment(var: &str) -> S {
    S::Assign(E::var(var), "+=", E::Integer(1))
}

impl<'tcx> Lx<'_, 'tcx> {
    fn fresh(&mut self, base: &str) -> String {
        self.temps += 1;
        format!("{base}{}", self.temps)
    }

    /// The `n`th type argument of the instance.
    fn type_arg(&self, n: usize) -> Ty<'tcx> {
        self.instance.args.type_at(n)
    }

    /// The element type of a slice, or of a reference or pointer to one.
    fn slice_elem(&self, t: Ty<'tcx>) -> Result<Ty<'tcx>> {
        let t = self.cx.pointee(t).map_or(t, |(p, _)| p);
        match t.kind() {
            ty::Slice(e) => Ok(*e),
            ty::Str => Ok(self.cx.tcx.types.u8),
            _ => self.cx.error(format!("`{t}` is not a slice")),
        }
    }

    /// The element type of the mapped type `t`, or of a reference to one.
    fn mapped_elem(&self, t: Ty<'tcx>) -> Result<Ty<'tcx>> {
        let t = self.cx.pointee(t).map_or(t, |(p, _)| p);
        match self.cx.mapped(t) {
            Some(Mapped::Array(e) | Mapped::Cursor(e)) => Ok(e),
            _ => self.cx.error(format!("`{t}` is not a mapped type")),
        }
    }

    fn variant(&self, t: Ty<'tcx>, name: &str) -> Result<VariantIdx> {
        let ty::Adt(def, _) = t.kind() else {
            return self.cx.error(format!("`{t}` is not an enum"));
        };
        def.variants()
            .iter_enumerated()
            .find(|(_, v)| v.name.as_str() == name)
            .map(|(i, _)| i)
            .ok_or_else(|| format!("`{t}` has no variant `{name}`"))
    }

    fn option_payload(&self, t: Ty<'tcx>) -> Ty<'tcx> {
        let ty::Adt(_, args) = t.kind() else { unreachable!("options are enums") };
        args.types().next().expect("options have a type argument")
    }

    /// A value of the `Option` type `t`.
    fn option(&mut self, t: Ty<'tcx>, value: Option<E>) -> Result<E> {
        let variant = self.variant(t, if value.is_some() { "Some" } else { "None" })?;
        let class = self.cx.variant_class(t, variant)?;
        let mut fields = Vec::new();
        if let Some(value) = value
            && !self.cx.is_zst(self.option_payload(t))
        {
            fields.push((self.cx.field_name(t, Some(variant), FieldIdx::ZERO), value));
        }
        Ok(E::Construct(class, fields))
    }

    /// The value an iterator yields for the element at `place`: a pointer to
    /// it when `item` is a reference type, else the element itself.
    fn item(&mut self, place: E, item: Ty<'tcx>, element: Ty<'tcx>) -> Result<E> {
        match self.cx.pointee(item) {
            Some((pointee, mutable)) if item != element => self.cx.reference(place, pointee, mutable, !mutable),
            _ => Ok(place),
        }
    }

    fn call(&mut self, instance: Instance<'tcx>, args: Vec<(E, Ty<'tcx>)>) -> Result<E> {
        let name = self.cx.function(instance)?;
        let args = args.into_iter().filter(|(_, t)| !self.cx.is_zst(*t)).map(|(e, _)| e).collect();
        Ok(E::var(name).call(args))
    }

    fn resolve(&self, def: DefId, args: &[Ty<'tcx>]) -> Instance<'tcx> {
        let tcx = self.cx.tcx;
        let args = tcx.mk_args_from_iter(args.iter().map(|&t| ty::GenericArg::from(t)));
        Instance::expect_resolve(tcx, self.cx.env, def, args, rustc_span::DUMMY_SP)
    }

    fn lang(&self, item: Option<DefId>, what: &str) -> Result<DefId> {
        item.ok_or_else(|| format!("no `{what}` lang item"))
    }

    fn trait_method(&self, trait_id: DefId, name: &str) -> Result<DefId> {
        self.cx
            .tcx
            .associated_item_def_ids(trait_id)
            .iter()
            .copied()
            .find(|&id| self.cx.tcx.item_name(id).as_str() == name)
            .ok_or_else(|| format!("no method `{name}`"))
    }

    /// A clone of the `t` at `place`.
    fn clone_of(&mut self, place: E, t: Ty<'tcx>) -> Result<E> {
        let tcx = self.cx.tcx;
        if tcx.type_is_copy_modulo_regions(self.cx.env, t) {
            return self.cx.copy(place, t);
        }
        let clone = self.lang(tcx.lang_items().clone_fn(), "clone")?;
        let instance = self.resolve(clone, &[t]);
        let reference = self.cx.reference(place, t, false, true)?;
        let ref_ty = Ty::new_imm_ref(tcx, tcx.lifetimes.re_erased, t);
        self.call(instance, vec![(reference, ref_ty)])
    }

    /// `FnMut::call_mut(f, args)` for `f: &mut F`, where `args` are the
    /// closure's arguments, untupled.
    fn call_mut(&mut self, f: E, f_ty: Ty<'tcx>, args: Vec<(E, Ty<'tcx>)>) -> Result<E> {
        let tcx = self.cx.tcx;
        let fn_mut = self.lang(tcx.lang_items().fn_mut_trait(), "FnMut")?;
        let call_mut = self.trait_method(fn_mut, "call_mut")?;
        let tuple = Ty::new_tup_from_iter(tcx, args.iter().map(|(_, t)| *t));
        let instance = self.resolve(call_mut, &[f_ty, tuple]);
        let receiver = Ty::new_mut_ref(tcx, tcx.lifetimes.re_erased, f_ty);
        let (inputs, _) = signature(self.cx, instance)?;
        let mut values = vec![(f, receiver)];
        if inputs.len() == args.len() + 1 {
            values.extend(args);
        } else {
            // The arguments stay a tuple.
            let mut fields = Vec::new();
            for (i, (value, t)) in args.into_iter().enumerate() {
                if !self.cx.is_zst(t) {
                    fields.push((self.cx.field_name(tuple, None, FieldIdx::from_usize(i)), value));
                }
            }
            values.push((E::Construct(self.cx.struct_class(tuple)?, fields), tuple));
        }
        self.call(instance, values)
    }

    /// `a == b` for places of types `ta` and `tb`.
    fn equal(&mut self, a: E, b: E, ta: Ty<'tcx>, tb: Ty<'tcx>) -> Result<E> {
        let tcx = self.cx.tcx;
        if ta == tb && (ta.is_integral() || ta.is_bool() || ta.is_char()) {
            return Ok(a.binary("==", b));
        }
        let eq_trait = self.lang(tcx.lang_items().eq_trait(), "PartialEq")?;
        let eq = self.trait_method(eq_trait, "eq")?;
        let instance = self.resolve(eq, &[ta, tb]);
        let ra = self.cx.reference(a, ta, false, true)?;
        let rb = self.cx.reference(b, tb, false, true)?;
        let erased = tcx.lifetimes.re_erased;
        self.call(instance, vec![(ra, Ty::new_imm_ref(tcx, erased, ta)), (rb, Ty::new_imm_ref(tcx, erased, tb))])
    }

    /// Runs `body` on each item of `iterable`, through its `IntoIterator`
    /// and `Iterator` impls.
    fn for_each(
        &mut self,
        iterable: E,
        iterable_ty: Ty<'tcx>,
        body: impl FnOnce(&mut Self, E, Ty<'tcx>) -> Result<Vec<S>>,
    ) -> Result<Vec<S>> {
        let (it, iter_ty, mut out) = self.into_iter(iterable, iterable_ty)?;
        out.extend(self.each(&it, iter_ty, body)?);
        Ok(out)
    }

    /// `let it = iterable.into_iter()`: the variable, its type and the
    /// statement.
    fn into_iter(&mut self, iterable: E, iterable_ty: Ty<'tcx>) -> Result<(String, Ty<'tcx>, Vec<S>)> {
        let tcx = self.cx.tcx;
        let into_iter = self.lang(tcx.lang_items().into_iter_fn(), "into_iter")?;
        let into_iter = self.resolve(into_iter, &[iterable_ty]);
        let iter_ty = signature(self.cx, into_iter)?.1;
        let it = self.fresh("it");
        let value = self.call(into_iter, vec![(iterable, iterable_ty)])?;
        Ok((it.clone(), iter_ty, vec![S::Let(it, None, value)]))
    }

    /// Runs `body` on each item iterator variable `it` yields, through its
    /// `Iterator` impl.
    fn each(
        &mut self,
        it: &str,
        iter_ty: Ty<'tcx>,
        body: impl FnOnce(&mut Self, E, Ty<'tcx>) -> Result<Vec<S>>,
    ) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let next = self.lang(tcx.lang_items().next_fn(), "next")?;
        let next = self.resolve(next, &[iter_ty]);
        let option_ty = signature(self.cx, next)?.1;
        let item_ty = self.option_payload(option_ty);
        let n = self.fresh("n");
        let mut out = Vec::new();
        let iter_ref = self.cx.reference(E::var(it), iter_ty, true, false)?;
        let iter_ref_ty = Ty::new_mut_ref(tcx, tcx.lifetimes.re_erased, iter_ty);
        let discriminant = self.cx.discriminant_helper(option_ty)?;
        let none = self.variant(option_ty, "None")?;
        let some = self.variant(option_ty, "Some")?;
        let narrow = self.cx.narrow_helper(option_ty, some)?;
        let item = if self.cx.is_zst(item_ty) {
            E::Null
        } else {
            E::var(narrow).call(vec![E::var(&n)]).field(self.cx.field_name(option_ty, Some(some), FieldIdx::ZERO))
        };
        let x = self.fresh("x");
        let mut step = vec![
            S::Let(n.clone(), None, self.call(next, vec![(iter_ref, iter_ref_ty)])?),
            S::If(
                E::var(discriminant).call(vec![E::var(&n)]).binary("==", self.cx.discriminant_value(option_ty, none)),
                vec![S::Break],
                None,
            ),
            S::Let(x.clone(), None, item),
        ];
        step.extend(body(self, E::var(x), item_ty)?);
        out.push(S::While(E::Bool(true), step));
        Ok(out)
    }

    /// `while i < len { body(i); i += 1 }`.
    fn count_up(&mut self, len: E, body: impl FnOnce(&mut Self, E) -> Result<Vec<S>>) -> Result<Vec<S>> {
        let i = self.fresh("i");
        let mut step = body(self, E::var(&i))?;
        step.push(increment(&i));
        Ok(vec![S::Let(i.clone(), None, E::Integer(0)), S::While(E::var(&i).binary("<", len), step)])
    }

    /// The referent of pointer argument `i`.
    fn referent(&mut self, i: usize) -> Result<E> {
        let (pointee, mutable) = self.cx.pointee(self.inputs[i]).ok_or("argument is not a pointer")?;
        match self.cx.pointer(pointee, mutable) {
            Pointer::Direct => Ok(arg(i)),
            Pointer::Cell => Ok(arg(i).field("get").invoke(vec![])),
            Pointer::View(_) => self.cx.error(format!("referent of slice pointer `{}`", self.inputs[i])),
        }
    }

    /// The unit-payload variant `name` of enum `t`.
    fn unit_variant(&mut self, t: Ty<'tcx>, name: &str) -> Result<E> {
        let variant = self.variant(t, name)?;
        Ok(E::Construct(self.cx.variant_class(t, variant)?, vec![]))
    }

    /// The inherent associated function `name` of the ADT `t`.
    /// The function this instance's MIR calls whose `key` is `target`, as
    /// called here: a generic helper reached through the instance's own
    /// type arguments.
    fn callee(&self, target: &str) -> Result<Instance<'tcx>> {
        self.callee_in(self.instance, target)
    }

    /// The function `instance`'s MIR calls whose key is `target`.
    fn callee_in(&self, instance: Instance<'tcx>, target: &str) -> Result<Instance<'tcx>> {
        let tcx = self.cx.tcx;
        let body = tcx.instance_mir(instance.def);
        for block in body.basic_blocks.iter() {
            let mir::TerminatorKind::Call { func, .. } = &block.terminator().kind else {
                continue;
            };
            let t = instance.instantiate_mir_and_normalize_erasing_regions(
                tcx,
                self.cx.env,
                ty::EarlyBinder::bind(tcx, func.ty(body, tcx)),
            );
            if let ty::FnDef(id, args) = *t.kind()
                && key(self.cx, id) == target
            {
                let args = args.no_bound_vars().ok_or("late-bound callee")?;
                return Ok(Instance::expect_resolve(tcx, self.cx.env, id, args, rustc_span::DUMMY_SP));
            }
        }
        self.cx.error(format!("`{}` calls no `{target}`", key(self.cx, instance.def_id())))
    }

    fn inherent(&self, t: Ty<'tcx>, name: &str) -> Result<Instance<'tcx>> {
        let tcx = self.cx.tcx;
        let ty::Adt(def, args) = t.kind() else {
            return self.cx.error(format!("`{t}` is not an ADT"));
        };
        let id = tcx
            .inherent_impls(def.did())
            .iter()
            .flat_map(|&i| tcx.associated_item_def_ids(i).iter().copied())
            .find(|&id| tcx.item_name(id).as_str() == name)
            .ok_or_else(|| format!("`{t}` has no `{name}`"))?;
        Ok(Instance::expect_resolve(tcx, self.cx.env, id, args, rustc_span::DUMMY_SP))
    }

    // Leaves.

    fn constructor(&mut self) -> Result<Vec<S>> {
        let t = self.output;
        if self.cx.transparent(t).is_some() {
            let inner = (0..self.inputs.len()).find(|&i| !self.cx.is_zst(self.inputs[i]));
            return Ok(vec![S::Return(inner.map_or(E::Null, arg))]);
        }
        let variant = match t.kind() {
            ty::Adt(def, _) if def.is_enum() => Some(def.variant_index_with_ctor_id(self.instance.def_id())),
            _ => None,
        };
        let class = match variant {
            Some(v) => self.cx.variant_class(t, v)?,
            None => self.cx.struct_class(t)?,
        };
        let mut fields = Vec::new();
        for (i, &input) in self.inputs.iter().enumerate() {
            if !self.cx.is_zst(input) {
                fields.push((self.cx.field_name(t, variant, FieldIdx::from_usize(i)), arg(i)));
            }
        }
        Ok(vec![S::Return(E::Construct(class, fields))])
    }

    fn none(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        Ok(vec![S::Return(self.option(output, None)?)])
    }

    fn arguments_new(&mut self) -> Result<Vec<S>> {
        let template = self.referent(0)?;
        let args = if self.cx.is_zst(self.inputs[1]) { E::Array(vec![]) } else { self.referent(1)? };
        let len = template.clone().method("length", vec![]);
        Ok(vec![S::Return(self.cx.arguments(template, E::Integer(0), len, false, args)?)])
    }

    fn arguments_from_str(&mut self) -> Result<Vec<S>> {
        let s = arg(0);
        let value = self.cx.arguments(s.clone().field("base"), s.clone().field("start"), s.field("len"), true, E::Array(vec![]))?;
        Ok(vec![S::Return(value)])
    }

    fn arguments_as_str(&mut self) -> Result<Vec<S>> {
        let a = self.referent(0)?;
        let output = self.output;
        let s = self.cx.view(self.cx.tcx.types.u8, a.clone().field("template"), a.clone().field("start"), a.clone().field("len"))?;
        let some = self.option(output, Some(s))?;
        let none = self.option(output, None)?;
        Ok(vec![S::If(a.field("literal"), vec![S::Return(some)], None), S::Return(none)])
    }

    /// The literal length of a `from_str` value; a template's pieces are
    /// only a capacity hint, so zero.
    fn arguments_capacity(&mut self) -> Result<Vec<S>> {
        let a = self.referent(0)?;
        Ok(vec![
            S::If(a.clone().field("literal"), vec![S::Return(a.field("len"))], None),
            S::Return(E::Integer(0)),
        ])
    }

    /// `Argument::new_*(x)`: binds `x` to the formatting function the
    /// constructor's body coerces to a fn pointer.
    fn argument_new(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let body = tcx.instance_mir(self.instance.def);
        let source = body
            .basic_blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                mir::StatementKind::Assign(assign) => match &assign.1 {
                    mir::Rvalue::Cast(
                        mir::CastKind::PointerCoercion(
                            ty::adjustment::PointerCoercion::ReifyFnPointer(_)
                            | ty::adjustment::PointerCoercion::ClosureFnPointer(_),
                            _,
                        ),
                        operand,
                        _,
                    ) => Some(operand.ty(body, tcx)),
                    _ => None,
                },
                _ => None,
            })
            .ok_or("no formatting function")?;
        let source = self.instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            self.cx.env,
            ty::EarlyBinder::bind(tcx, source),
        );
        let source = self.cx.strip_patterns(source);
        let callee = match *source.kind() {
            ty::FnDef(id, args) => {
                let args = args.no_bound_vars().ok_or("late-bound formatting function")?;
                Instance::expect_resolve(tcx, self.cx.env, id, args, rustc_span::DUMMY_SP)
            }
            ty::Closure(id, args) => Instance::new_raw(id, args),
            _ => return self.cx.error(format!("formatting function of type `{source}`")),
        };
        let (inputs, _) = signature(self.cx, callee)?;
        let (formatter, result) = self.cx.fmt_types()?;
        // The value and the formatter are the last two parameters, after a
        // closure's environment.
        let n = inputs.len();
        let args = inputs
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                let value = if i + 2 == n {
                    arg(0)
                } else if i + 1 == n {
                    E::var("f")
                } else {
                    E::Null
                };
                (value, t)
            })
            .collect();
        let call = self.call(callee, args)?;
        let fmt = E::Lambda(vec![("f".into(), self.cx.ty(formatter)?)], self.cx.ty(result)?, vec![S::Return(call)]);
        Ok(vec![S::Return(self.cx.argument(fmt, E::Integer(0))?)])
    }

    /// `n._fmt(buf)`: the decimal digits of unsigned `n`. They go in a new
    /// array rather than `buf`, which only bounds their length.
    fn decimal(&mut self) -> Result<Vec<S>> {
        let div = self.cx.u64_helper("div");
        let int = |v: u128| E::Integer(v);
        let x = || E::var("x");
        let digit = |q: E| S::Eval(E::var("d").method("push", vec![x().binary("-", q.binary("*", int(10))).binary("+", int(48))]));
        let quotient = E::var(div).call(vec![x(), int(10)]);
        let view = self.cx.view(self.cx.tcx.types.u8, E::var("s"), int(0), E::var("s").method("length", vec![]))?;
        Ok(vec![
            S::Let("d".into(), Some(B::Array(Box::new(B::Int))), E::Array(vec![])),
            S::Let("x".into(), Some(B::Int), arg(0)),
            S::While(
                E::Bool(true),
                vec![
                    S::Let("q".into(), Some(B::Int), quotient),
                    digit(E::var("q")),
                    S::Assign(x(), "=", E::var("q")),
                    S::If(x().binary("==", int(0)), vec![S::Break], None),
                ],
            ),
            S::Let("s".into(), Some(B::Array(Box::new(B::Int))), E::Array(vec![])),
            S::Let("i".into(), Some(B::Int), E::var("d").method("length", vec![]).binary("-", int(1))),
            S::While(
                E::var("i").binary(">=", int(0)),
                vec![S::Eval(E::var("s").method("push", vec![E::var("d").index(E::var("i"))])), S::Assign(E::var("i"), "-=", int(1))],
            ),
            S::Return(view),
        ])
    }

    /// The number of UTF-8 sequences in a `&str`: its bytes that are not
    /// continuation bytes.
    fn count_chars(&mut self) -> Result<Vec<S>> {
        let mut out = vec![S::Let("c".into(), Some(B::Int), E::Integer(0))];
        out.extend(self.count_up(arg(0).field("len"), |_, i| {
            let byte = view_elem(&arg(0), i);
            Ok(vec![S::If(
                byte.binary("&", E::Integer(0xc0)).binary("!=", E::Integer(0x80)),
                vec![increment("c")],
                None,
            )])
        })?);
        out.push(S::Return(E::var("c")));
        Ok(out)
    }

    /// `panic_fmt(args)`: formats the message into a `String` and panics
    /// with it.
    fn panic_fmt(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let string_def = self.lang(tcx.lang_items().string(), "String")?;
        let string_ty = tcx.type_of(string_def).instantiate_identity().skip_normalization();
        let (formatter, _) = self.cx.fmt_types()?;
        let (formatter_ty, _) = self.cx.pointee(formatter).ok_or("formatter is not a pointer")?;
        let formatter_new = self.inherent(formatter_ty, "new")?;
        let output_ty = signature(self.cx, formatter_new)?.0[0];
        let (dyn_ty, _) = self.cx.pointee(output_ty).ok_or("output is not a pointer")?;
        let ty::Adt(formatter_def, _) = formatter_ty.kind() else {
            return self.cx.error("`Formatter` is not a struct");
        };
        let fmt_module = tcx.parent(formatter_def.did());
        let write = tcx
            .module_children(fmt_module)
            .iter()
            .filter_map(|child| child.res.opt_def_id())
            .find(|&id| tcx.item_name(id).as_str() == "write" && matches!(tcx.def_kind(id), hir::def::DefKind::Fn))
            .ok_or("no `core::fmt::write`")?;
        let write = self.resolve(write, &[]);
        let new = self.inherent(string_ty, "new")?;
        let string_ref = Ty::new_mut_ref(tcx, tcx.lifetimes.re_erased, string_ty);
        let reference = self.cx.reference(E::var("s"), string_ty, true, false)?;
        let output = self.cx.trait_object(reference, string_ref, string_ty, dyn_ty)?;
        let bytes = E::var("s").field(self.cx.field_name(string_ty, None, FieldIdx::ZERO));
        let text = E::var("string").method("from_utf8", vec![E::var("uint8array").method("from_array", vec![bytes])]);
        let text = E::Catch(
            Box::new(text),
            crate::baml_codegen::Catch::Errors,
            "e".into(),
            vec![crate::baml_codegen::Arm {
                pattern: crate::baml_codegen::Pattern::Wildcard,
                guard: None,
                body: E::String("panic message is not UTF-8".into()),
            }],
        );
        Ok(vec![
            S::Let("s".into(), None, self.call(new, vec![])?),
            S::Eval(self.call(write, vec![(output, output_ty), (arg(0), self.inputs[0])])?),
            S::Eval(E::var("baml").field("sys").method("panic", vec![text])),
        ])
    }

    /// `join_generic_copy(slice, sep)`: each item's elements, through
    /// `Borrow<B>` and `AsRef<[T]>`, with `sep`'s between them.
    fn join(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let (b, t, s) = (self.type_arg(0), self.type_arg(1), self.type_arg(2));
        let erased = tcx.lifetimes.re_erased;
        let item = |lx: &Self, name: &str, method: &str| -> Result<DefId> {
            let id = tcx.get_diagnostic_item(rustc_span::Symbol::intern(name)).ok_or_else(|| format!("no `{name}`"))?;
            lx.trait_method(id, method)
        };
        let borrow = self.resolve(item(self, "Borrow", "borrow")?, &[s, b]);
        let as_ref = self.resolve(item(self, "AsRef", "as_ref")?, &[b, Ty::new_slice(tcx, t)]);
        let element = self.cx.ty(t)?;
        let push_all = |lx: &mut Self, view: E| -> Result<Vec<S>> {
            lx.count_up(view.clone().field("len"), |lx, k| {
                let value = lx.cx.copy(view_elem(&view, k), t)?;
                Ok(vec![S::Eval(E::var("r").method("push", vec![value]))])
            })
        };
        let separator = push_all(self, arg(1))?;
        let reference = self.cx.reference(view_elem(&arg(0), E::var("i")), s, false, true)?;
        let borrowed = self.call(borrow, vec![(reference, Ty::new_imm_ref(tcx, erased, s))])?;
        let elements = self.call(as_ref, vec![(borrowed, Ty::new_imm_ref(tcx, erased, b))])?;
        let mut step = vec![S::If(E::var("i").binary(">", E::Integer(0)), separator, None)];
        step.push(S::Let("v".into(), None, elements));
        step.extend(push_all(self, E::var("v"))?);
        step.push(increment("i"));
        Ok(vec![
            S::Let("r".into(), Some(B::Array(Box::new(element))), E::Array(vec![])),
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
            S::While(E::var("i").binary("<", arg(0).field("len")), step),
            S::Return(E::var("r")),
        ])
    }

    fn argument_count(&mut self) -> Result<Vec<S>> {
        let count = self.referent(0)?;
        Ok(vec![
            S::If(
                count.clone().binary(">", E::Integer(u128::from(u16::MAX))),
                vec![S::Eval(panic("Formatting argument out of range"))],
                None,
            ),
            S::Return(self.cx.count_argument(count)?),
        ])
    }

    /// `core::fmt::write(output, args)`: interprets the template (see
    /// `core::fmt::Arguments`): literal pieces go to `output.write_str`,
    /// placeholders to their argument's formatting function.
    fn fmt_write(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let output = self.output;
        let (dyn_ty, _) = self.cx.pointee(self.inputs[0]).ok_or("output is not a pointer")?;
        let index = self
            .cx
            .vtable(dyn_ty, dyn_ty)?
            .iter()
            .position(|e| matches!(e, ty::VtblEntry::Method(m) if tcx.item_name(m.def_id()).as_str() == "write_str"))
            .ok_or("`Write` has no `write_str`")?;
        let u8_ty = tcx.types.u8;
        let int = |v: u128| E::Integer(v);
        let t = |offset: u128| {
            let at = if offset == 0 { E::var("p") } else { E::var("p").binary("+", int(offset)) };
            E::var("t").index(at)
        };
        let le = |bytes: u128| {
            (1..bytes).fold(t(0), |acc, i| acc.binary("|", t(i).binary("<<", int(8 * i))))
        };
        let advance = |by: E| S::Assign(E::var("p"), "+=", by);
        let discriminant = self.cx.discriminant_helper(output)?;
        let err = self.variant(output, "Err")?;
        let err = self.cx.discriminant_value(output, err);
        let check = |r: &str| {
            S::If(
                E::var(discriminant.clone()).call(vec![E::var(r)]).binary("==", err.clone()),
                vec![S::Return(E::var(r))],
                None,
            )
        };
        let write_piece = |lx: &mut Self, r: &str, len: E| -> Result<Vec<S>> {
            let s = lx.cx.view(u8_ty, E::var("t"), E::var("p"), len.clone())?;
            Ok(vec![
                S::Let(r.into(), None, arg(0).field(format!("m{index}")).invoke(vec![s])),
                advance(len),
                check(r),
            ])
        };

        let (formatter, _) = self.cx.fmt_types()?;
        let (formatter_ty, _) = self.cx.pointee(formatter).ok_or("formatter is not a pointer")?;
        let formatter_new = self.inherent(formatter_ty, "new")?;
        let options_ty = signature(self.cx, formatter_new)?.0[1];
        let options_new = self.inherent(options_ty, "new")?;
        let ty::Adt(options_def, _) = options_ty.kind() else {
            return self.cx.error("`FormattingOptions` is not a struct");
        };
        let option_field = |lx: &Self, name: &str| -> Result<E> {
            let index = options_def
                .non_enum_variant()
                .fields
                .iter_enumerated()
                .find(|(_, f)| f.name.as_str() == name)
                .map(|(i, _)| i)
                .ok_or_else(|| format!("`FormattingOptions` has no `{name}`"))?;
            Ok(E::var("o").field(lx.cx.field_name(options_ty, None, index)))
        };
        let flags = option_field(self, "flags")?;
        let width = option_field(self, "width")?;
        let precision = option_field(self, "precision")?;
        let args = || E::var("a1").field("args");
        let bit = |b: u128| E::var("n").binary("&", int(b)).binary("!=", int(0));
        let fm = self.call(formatter_new, vec![(arg(0), self.inputs[0]), (E::var("o"), options_ty)])?;
        let fm_ref = self.cx.reference(E::var("fm"), formatter_ty, true, false)?;
        let placeholder = vec![
            S::Let("o".into(), None, self.call(options_new, vec![])?),
            S::If(bit(1), vec![S::Assign(flags, "=", le(4)), advance(int(4))], None),
            S::If(bit(2), vec![S::Assign(width.clone(), "=", le(2)), advance(int(2))], None),
            S::If(bit(4), vec![S::Assign(precision.clone(), "=", le(2)), advance(int(2))], None),
            S::If(bit(8), vec![S::Assign(E::var("k"), "=", le(2)), advance(int(2))], None),
            S::If(bit(16), vec![S::Assign(width.clone(), "=", args().index(width).field("count"))], None),
            S::If(bit(32), vec![S::Assign(precision.clone(), "=", args().index(precision).field("count"))], None),
            S::Let("fm".into(), None, fm),
            S::Let("r3".into(), None, args().index(E::var("k")).field("fmt").invoke(vec![fm_ref])),
            S::Assign(E::var("k"), "+=", int(1)),
            check("r3"),
        ];
        let short = write_piece(self, "r1", E::var("n"))?;
        let mut long = vec![S::Let("m".into(), Some(B::Int), le(2)), advance(int(2))];
        long.extend(write_piece(self, "r2", E::var("m"))?);
        let ok = self.unit_variant(output, "Ok")?;
        let literal = self.cx.view(u8_ty, arg(1).field("template"), arg(1).field("start"), arg(1).field("len"))?;
        Ok(vec![
            S::If(
                arg(1).field("literal"),
                vec![S::Return(arg(0).field(format!("m{index}")).invoke(vec![literal]))],
                None,
            ),
            S::Let("t".into(), None, arg(1).field("template")),
            S::Let("p".into(), Some(B::Int), arg(1).field("start")),
            S::Let("k".into(), Some(B::Int), int(0)),
            S::While(
                E::Bool(true),
                vec![
                    S::Let("n".into(), Some(B::Int), t(0)),
                    advance(int(1)),
                    S::If(E::var("n").binary("==", int(0)), vec![S::Break], None),
                    S::If(
                        E::var("n").binary("<", int(0x80)),
                        short,
                        Some(vec![S::If(E::var("n").binary("==", int(0x80)), long, Some(placeholder))]),
                    ),
                ],
            ),
            S::Return(ok),
        ])
    }

    fn nothing(&mut self) -> Result<Vec<S>> {
        Ok(vec![])
    }

    /// Pointers made in BAML always point at a value.
    fn never(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(E::Bool(false))])
    }

    /// The UTF-8 encoding of code point `code`, a byte at a time to `emit`.
    fn utf8(&mut self, code: E, emit: impl Fn(E) -> S) -> Vec<S> {
        let c = || code.clone();
        let int = |v: u128| E::Integer(v);
        let tail = |shift: u128| {
            let shifted = if shift == 0 { c() } else { c().binary(">>", int(shift)) };
            int(0x80).binary("|", shifted.binary("&", int(0x3f)))
        };
        let branch = |lead: E, tails: &[u128]| {
            let mut out = vec![emit(lead)];
            for &shift in tails {
                out.push(emit(tail(shift)));
            }
            out
        };
        let four = branch(int(0xf0).binary("|", c().binary(">>", int(18))), &[12, 6, 0]);
        let three = branch(int(0xe0).binary("|", c().binary(">>", int(12))), &[6, 0]);
        let two = branch(int(0xc0).binary("|", c().binary(">>", int(6))), &[0]);
        let one = branch(c(), &[]);
        vec![S::If(
            c().binary("<", int(0x80)),
            one,
            Some(vec![S::If(
                c().binary("<", int(0x800)),
                two,
                Some(vec![S::If(c().binary("<", int(0x10000)), three, Some(four))]),
            )]),
        )]
    }

    fn string_push(&mut self) -> Result<Vec<S>> {
        let bytes = arg(0).field("vec");
        Ok(self.utf8(arg(1), |byte| S::Eval(bytes.clone().method("push", vec![byte]))))
    }

    fn encode_utf8_raw(&mut self) -> Result<Vec<S>> {
        let mut out = vec![S::Let("w".into(), Some(B::Array(Box::new(B::Int))), E::Array(vec![]))];
        out.extend(self.utf8(arg(0), |byte| S::Eval(E::var("w").method("push", vec![byte]))));
        out.push(S::If(
            arg(1).field("len").binary("<", E::var("w").method("length", vec![])),
            vec![S::Eval(panic("encode_utf8: buffer does not have enough bytes to encode code point"))],
            None,
        ));
        out.extend(self.count_up(E::var("w").method("length", vec![]), |_, i| {
            Ok(vec![S::Assign(view_elem(&arg(1), i.clone()), "=", E::var("w").index(i))])
        })?);
        let view = self.cx.view(self.cx.tcx.types.u8, arg(1).field("base"), arg(1).field("start"), E::var("w").method("length", vec![]))?;
        out.push(S::Return(view));
        Ok(out)
    }

    fn drop_object(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Eval(arg(0).field("drop").invoke(vec![]))])
    }

    fn empty_array(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(E::Array(vec![]))])
    }

    fn vec_push(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Eval(arg(0).method("push", vec![arg(1)]))])
    }

    fn vec_pop(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let none = self.option(output, None)?;
        let some = self.option(output, Some(E::var("x")))?;
        let last = arg(0).method("length", vec![]).binary("-", E::Integer(1));
        Ok(vec![
            S::If(arg(0).method("length", vec![]).binary("==", E::Integer(0)), vec![S::Return(none)], None),
            S::Let("x".into(), None, arg(0).index(last.clone())),
            S::Eval(arg(0).method("remove_at", vec![last])),
            S::Return(some),
        ])
    }

    fn vec_len(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(arg(0).method("length", vec![]))])
    }

    fn vec_is_empty(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(arg(0).method("length", vec![]).binary("==", E::Integer(0)))])
    }

    fn vec_clear(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Eval(arg(0).method("clear", vec![]))])
    }

    fn vec_truncate(&mut self) -> Result<Vec<S>> {
        let len = || arg(0).method("length", vec![]);
        Ok(vec![S::While(
            len().binary(">", arg(1)),
            vec![S::Eval(arg(0).method("remove_at", vec![len().binary("-", E::Integer(1))]))],
        )])
    }

    /// `v.drain(range)`: takes the elements out of `v` now, into the array
    /// the `Drain` yields.
    fn vec_drain(&mut self) -> Result<Vec<S>> {
        let range_fn = self.callee("core::slice::index::range")?;
        let (mut out, taken) = self.remove_range(range_fn)?;
        out.push(S::Return(taken));
        Ok(out)
    }

    /// Statements removing range `arg(1)` of `Vec` `arg(0)`, checked by
    /// `range_fn` (`core::slice::index::range`), and a view of the removed
    /// elements. They leave the range's start in `s`.
    fn remove_range(&mut self, range_fn: Instance<'tcx>) -> Result<(Vec<S>, E)> {
        let element = self.mapped_elem(self.inputs[0])?;
        let (inputs, range) = signature(self.cx, range_fn)?;
        let bounds = inputs[1];
        let end = self.cx.field_name(bounds, None, FieldIdx::ZERO);
        let bounds_value = E::Construct(self.cx.struct_class(bounds)?, vec![(end, arg(0).method("length", vec![]))]);
        let r = self.call(range_fn, vec![(arg(1), self.inputs[1]), (bounds_value, bounds)])?;
        let start = self.cx.field_name(range, None, FieldIdx::ZERO);
        let end = self.cx.field_name(range, None, FieldIdx::from_u32(1));
        let out = vec![
            S::Let("r".into(), None, r),
            S::Let("s".into(), Some(B::Int), E::var("r").field(start)),
            S::Let("e".into(), Some(B::Int), E::var("r").field(end)),
            S::Let("taken".into(), None, arg(0).method("slice", vec![E::var("s"), E::var("e")])),
            S::Let("k".into(), Some(B::Int), E::var("s")),
            S::While(
                E::var("k").binary("<", E::var("e")),
                vec![S::Eval(arg(0).method("remove_at", vec![E::var("s")])), increment("k")],
            ),
        ];
        let taken = self.cx.view(element, E::var("taken"), E::Integer(0), E::var("e").binary("-", E::var("s")))?;
        Ok((out, taken))
    }

    /// `v.splice(range, replace_with)`: removes the range and puts the
    /// replacements in its place. std inserts them when the `Splice` drops;
    /// `v` is borrowed until then, so only the order of side effects of the
    /// replacement iterator against the caller's code can differ.
    fn vec_splice(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let drain = self.callee("alloc::vec::Vec::drain")?;
        let range_fn = self.callee_in(drain, "core::slice::index::range")?;
        let (mut out, taken) = self.remove_range(range_fn)?;
        let (it, iter_ty, into_iter) = self.into_iter(arg(2), self.inputs[2])?;
        out.extend(into_iter);
        out.push(S::Let("tail".into(), None, arg(0).method("slice", vec![E::var("s"), arg(0).method("length", vec![])])));
        out.push(Self::shrink_to(arg(0), E::var("s")));
        out.extend(self.each(&it, iter_ty, |lx, item, item_ty| lx.push_item(arg(0), item, item_ty, element))?);
        out.push(S::For("x".into(), E::var("tail"), vec![S::Eval(arg(0).method("push", vec![E::var("x")]))]));
        let output = self.output;
        let mut fields = vec![(self.named_field(output, "drain")?, taken)];
        if !self.cx.is_zst(iter_ty) {
            fields.push((self.named_field(output, "replace_with")?, E::var(&it)));
        }
        out.push(S::Return(E::Construct(self.cx.struct_class(output)?, fields)));
        Ok(out)
    }

    /// Statements removing the elements of array `v` from index `len` on.
    fn shrink_to(v: E, len: E) -> S {
        let last = v.clone().method("length", vec![]);
        S::While(last.clone().binary(">", len), vec![S::Eval(v.method("remove_at", vec![last.binary("-", E::Integer(1))]))])
    }

    /// The `&mut F` for closure argument `i`, which the leaf owns.
    fn closure_arg(&mut self, i: usize) -> Result<(E, Ty<'tcx>)> {
        let f = self.inputs[i];
        Ok((self.cx.reference(arg(i), f, true, false)?, f))
    }

    /// `v.retain(f)`: keeps, in order, the elements for which `f` holds.
    fn vec_retain(&mut self, mutable: bool) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let element = self.mapped_elem(self.inputs[0])?;
        let (f, f_ty) = self.closure_arg(1)?;
        let item = self.cx.reference(arg(0).index(E::var("i")), element, mutable, !mutable)?;
        let item_ty = if mutable {
            Ty::new_mut_ref(tcx, tcx.lifetimes.re_erased, element)
        } else {
            Ty::new_imm_ref(tcx, tcx.lifetimes.re_erased, element)
        };
        let keep = self.call_mut(f, f_ty, vec![(item, item_ty)])?;
        Ok(vec![
            S::Let("w".into(), Some(B::Int), E::Integer(0)),
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
            S::While(
                E::var("i").binary("<", arg(0).method("length", vec![])),
                vec![
                    S::If(
                        keep,
                        vec![S::Assign(arg(0).index(E::var("w")), "=", arg(0).index(E::var("i"))), increment("w")],
                        None,
                    ),
                    increment("i"),
                ],
            ),
            Self::shrink_to(arg(0), E::var("w")),
        ])
    }

    /// `v.dedup_by(same)`: drops each element `same` as the last one kept.
    fn vec_dedup_by(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let element = self.mapped_elem(self.inputs[0])?;
        let (f, f_ty) = self.closure_arg(1)?;
        let item_ty = Ty::new_mut_ref(tcx, tcx.lifetimes.re_erased, element);
        let current = self.cx.reference(arg(0).index(E::var("i")), element, true, false)?;
        let kept = self.cx.reference(arg(0).index(E::var("w").binary("-", E::Integer(1))), element, true, false)?;
        let same = self.call_mut(f, f_ty, vec![(current, item_ty), (kept, item_ty)])?;
        Ok(vec![
            S::Let("w".into(), Some(B::Int), E::Integer(1)),
            S::Let("i".into(), Some(B::Int), E::Integer(1)),
            S::If(arg(0).method("length", vec![]).binary("<", E::Integer(2)), vec![S::Return(E::Null)], None),
            S::While(
                E::var("i").binary("<", arg(0).method("length", vec![])),
                vec![
                    S::If(
                        E::Not(Box::new(same)),
                        vec![S::Assign(arg(0).index(E::var("w")), "=", arg(0).index(E::var("i"))), increment("w")],
                        None,
                    ),
                    increment("i"),
                ],
            ),
            Self::shrink_to(arg(0), E::var("w")),
        ])
    }

    /// `v.append(other)`: moves the elements of `other` to the end of `v`.
    fn vec_append(&mut self) -> Result<Vec<S>> {
        let mut out = self.count_up(arg(1).method("length", vec![]), |_, i| {
            Ok(vec![S::Eval(arg(0).method("push", vec![arg(1).index(i)]))])
        })?;
        out.push(Self::shrink_to(arg(1), E::Integer(0)));
        Ok(out)
    }

    /// `v.resize(n, value)`: truncates, or pads with clones of `value`.
    fn vec_resize(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let item = self.clone_of(arg(2), element)?;
        Ok(vec![
            Self::shrink_to(arg(0), arg(1)),
            S::While(
                arg(0).method("length", vec![]).binary("<", arg(1)),
                vec![S::Eval(arg(0).method("push", vec![item]))],
            ),
        ])
    }

    /// `s.repeat(n)`: `n` copies of the elements of `s`, one after another.
    fn slice_repeat(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0])?;
        let mut out = vec![S::Let("r".into(), Some(self.cx.ty(self.output)?), E::Array(vec![]))];
        let inner = self.count_up(arg(0).field("len"), |lx, i| {
            let item = lx.clone_of(view_elem(&arg(0), i), element)?;
            Ok(vec![S::Eval(E::var("r").method("push", vec![item]))])
        })?;
        out.extend(self.count_up(arg(1), |_, _| Ok(inner))?);
        out.push(S::Return(E::var("r")));
        Ok(out)
    }

    fn vec_insert(&mut self) -> Result<Vec<S>> {
        let len = || arg(0).method("length", vec![]);
        Ok(vec![
            S::If(
                arg(1).binary(">", len()),
                vec![S::Eval(panic("insertion index is out of bounds"))],
                None,
            ),
            S::Eval(arg(0).method("push", vec![arg(2)])),
            S::Let("j".into(), None, len().binary("-", E::Integer(1))),
            S::While(
                E::var("j").binary(">", arg(1)),
                vec![
                    S::Assign(arg(0).index(E::var("j")), "=", arg(0).index(E::var("j").binary("-", E::Integer(1)))),
                    S::Assign(E::var("j"), "-=", E::Integer(1)),
                ],
            ),
            S::Assign(arg(0).index(arg(1)), "=", arg(2)),
        ])
    }

    fn vec_remove(&mut self) -> Result<Vec<S>> {
        Ok(vec![
            S::If(
                arg(1).binary(">=", arg(0).method("length", vec![])),
                vec![S::Eval(panic("removal index is out of bounds"))],
                None,
            ),
            S::Let("x".into(), None, arg(0).index(arg(1))),
            S::Eval(arg(0).method("remove_at", vec![arg(1)])),
            S::Return(E::var("x")),
        ])
    }

    fn vec_swap_remove(&mut self) -> Result<Vec<S>> {
        let last = arg(0).method("length", vec![]).binary("-", E::Integer(1));
        Ok(vec![
            S::If(
                arg(1).binary(">=", arg(0).method("length", vec![])),
                vec![S::Eval(panic("swap_remove index is out of bounds"))],
                None,
            ),
            S::Let("x".into(), None, arg(0).index(arg(1))),
            S::Assign(arg(0).index(arg(1)), "=", arg(0).index(last.clone())),
            S::Eval(arg(0).method("remove_at", vec![last])),
            S::Return(E::var("x")),
        ])
    }

    fn vec_view(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let view = self.cx.view(element, arg(0), E::Integer(0), arg(0).method("length", vec![]))?;
        Ok(vec![S::Return(view)])
    }

    fn vec_extend_from_slice(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[1])?;
        self.count_up(arg(1).field("len"), |lx, i| {
            let item = lx.clone_of(view_elem(&arg(1), i), element)?;
            Ok(vec![S::Eval(arg(0).method("push", vec![item]))])
        })
    }

    fn vec_clone(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let mut out = vec![S::Let("r".into(), Some(self.cx.ty(self.output)?), E::Array(vec![]))];
        out.extend(self.count_up(arg(0).method("length", vec![]), |lx, i| {
            let item = lx.clone_of(arg(0).index(i), element)?;
            Ok(vec![S::Eval(E::var("r").method("push", vec![item]))])
        })?);
        out.push(S::Return(E::var("r")));
        Ok(out)
    }

    /// Pushes `item` of type `item_ty` onto array `target` of `element`s,
    /// copying it out when the iterator yields references.
    fn push_item(&mut self, target: E, item: E, item_ty: Ty<'tcx>, element: Ty<'tcx>) -> Result<Vec<S>> {
        let value = if item_ty == element {
            item
        } else {
            match self.cx.pointer(element, false) {
                Pointer::Cell => item.field("get").invoke(vec![]),
                _ => self.cx.copy(item, element)?,
            }
        };
        Ok(vec![S::Eval(target.method("push", vec![value]))])
    }

    fn vec_extend(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let iterable_ty = self.inputs[1];
        self.for_each(arg(1), iterable_ty, |lx, item, item_ty| lx.push_item(arg(0), item, item_ty, element))
    }

    fn vec_from_iter(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.output)?;
        let iterable_ty = self.inputs[0];
        let mut out = vec![S::Let("r".into(), Some(self.cx.ty(self.output)?), E::Array(vec![]))];
        out.extend(self.for_each(arg(0), iterable_ty, |lx, item, item_ty| {
            lx.push_item(E::var("r"), item, item_ty, element)
        })?);
        out.push(S::Return(E::var("r")));
        Ok(out)
    }

    fn slice_to_vec(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0])?;
        let mut out = vec![S::Let("r".into(), Some(self.cx.ty(self.output)?), E::Array(vec![]))];
        out.extend(self.count_up(arg(0).field("len"), |lx, i| {
            let item = lx.clone_of(view_elem(&arg(0), i), element)?;
            Ok(vec![S::Eval(E::var("r").method("push", vec![item]))])
        })?);
        out.push(S::Return(E::var("r")));
        Ok(out)
    }

    /// An `Arc<[T]>` or `Rc<[T]>` (or of `str`) of a copy of slice `arg(0)`.
    fn shared_from_slice(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0])?;
        let (mut out, data) = self.copy_view(arg(0), element)?;
        out.push(S::Return(self.shared(data)?));
        Ok(out)
    }

    /// A `Box<[T]>` or `Box<str>` of a copy of slice `arg(0)`.
    fn box_from_slice(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0])?;
        let (mut out, data) = self.copy_view(arg(0), element)?;
        out.push(S::Return(data));
        Ok(out)
    }

    /// Statements cloning the `element`s of `view` into a new array, and a
    /// view of all of it.
    fn copy_view(&mut self, view: E, element: Ty<'tcx>) -> Result<(Vec<S>, E)> {
        let r = self.fresh("r");
        let mut out = vec![S::Let(r.clone(), Some(B::Array(Box::new(self.cx.ty(element)?))), E::Array(vec![]))];
        out.extend(self.count_up(view.clone().field("len"), |lx, i| {
            let item = lx.clone_of(view_elem(&view, i), element)?;
            Ok(vec![S::Eval(E::var(&r).method("push", vec![item]))])
        })?);
        let data = self.cx.view(element, E::var(&r), E::Integer(0), view.field("len"))?;
        Ok((out, data))
    }

    /// `boxed.clone()`: a box of a clone of its contents. A `Box` is its
    /// pointer, so a new one is a new pointer to the clone.
    fn box_clone(&mut self) -> Result<Vec<S>> {
        let boxed = self.referent(0)?;
        let contents = self.output.expect_boxed_ty();
        match self.cx.pointer(contents, true) {
            Pointer::Direct => Ok(vec![S::Return(self.clone_of(boxed, contents)?)]),
            Pointer::Cell => {
                let c = self.fresh("c");
                let cloned = self.clone_of(boxed.field("get").invoke(vec![]), contents)?;
                let pointer = self.cx.reference(E::var(&c), contents, true, false)?;
                Ok(vec![S::Let(c, None, cloned), S::Return(pointer)])
            }
            Pointer::View(element) => {
                let (mut out, data) = self.copy_view(boxed, element)?;
                out.push(S::Return(data));
                Ok(out)
            }
        }
    }

    /// An `Arc<str>` or `Rc<str>` sharing the bytes of `String` `arg(0)`.
    fn shared_from_string(&mut self) -> Result<Vec<S>> {
        let (name, vec) = self.cx.newtype_field(self.inputs[0]).ok_or("`String` is not a wrapper")?;
        let bytes = arg(0).field(name);
        let element = self.mapped_elem(vec)?;
        let data = self.cx.view(element, bytes.clone(), E::Integer(0), bytes.method("length", vec![]))?;
        Ok(vec![S::Return(self.shared(data)?)])
    }

    /// The output `Arc` or `Rc` of a new allocation holding `data`, with
    /// one strong and one weak reference: the counters are its fields
    /// other than the value.
    fn shared(&mut self, data: E) -> Result<E> {
        let output = self.output;
        let pointer = self.cx.field_tys(output, None)?[0];
        let raw = self.cx.newtype_field(pointer).ok_or("shared pointer")?.1;
        let (inner, _) = self.cx.pointee(raw).ok_or("shared pointer")?;
        let tys = self.cx.field_tys(inner, None)?;
        let last = tys.len() - 1;
        let mut fields = Vec::new();
        for (i, t) in tys.into_iter().enumerate() {
            if self.cx.is_zst(t) {
                continue;
            }
            let value = if i == last {
                data.clone()
            } else {
                self.cx.rewrap(E::Integer(1), self.cx.tcx.types.usize, t)?
            };
            fields.push((self.cx.field_name(inner, None, FieldIdx::from_usize(i)), value));
        }
        let value = E::Construct(self.cx.struct_class(inner)?, fields);
        self.cx.rewrap(value, raw, output)
    }

    fn slice_copy_from(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0])?;
        let mut out = vec![S::If(
            arg(0).field("len").binary("!=", arg(1).field("len")),
            vec![S::Eval(panic("source slice length does not match destination slice length"))],
            None,
        )];
        out.extend(self.count_up(arg(0).field("len"), |lx, i| {
            let item = lx.clone_of(view_elem(&arg(1), i.clone()), element)?;
            Ok(vec![S::Assign(view_elem(&arg(0), i), "=", item)])
        })?);
        Ok(out)
    }

    fn slice_swap(&mut self) -> Result<Vec<S>> {
        Ok(vec![
            S::Let("t".into(), None, view_elem(&arg(0), arg(1))),
            S::Assign(view_elem(&arg(0), arg(1)), "=", view_elem(&arg(0), arg(2))),
            S::Assign(view_elem(&arg(0), arg(2)), "=", E::var("t")),
        ])
    }

    /// `sort(v, is_less)`: a bottom-up merge sort, which is stable.
    fn merge_sort(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let t = self.slice_elem(self.inputs[0])?;
        let (f_ty, _) = self.cx.pointee(self.inputs[1]).ok_or("comparator is not a pointer")?;
        let element = self.cx.ty(t)?;
        let erased = tcx.lifetimes.re_erased;
        let t_ref = Ty::new_imm_ref(tcx, erased, t);
        let item = |var: &str| E::var("src").index(E::var(var));
        let right = self.cx.reference(item("r"), t, false, true)?;
        let left = self.cx.reference(item("l"), t, false, true)?;
        let less = self.call_mut(arg(1), f_ty, vec![(right, t_ref), (left, t_ref)])?;
        let int = |v: u128| E::Integer(v);
        let min = |a: E, b: E| a.clone().binary("<", b.clone()).select(a, b);
        let take = |var: &str| vec![S::Eval(E::var("tmp").method("push", vec![item(var)])), increment(var)];
        let array = || Some(B::Array(Box::new(element.clone())));
        let mut out = vec![S::Let("n".into(), Some(B::Int), arg(0).field("len")), S::Let("src".into(), array(), E::Array(vec![]))];
        out.extend(self.count_up(E::var("n"), |_, i| {
            Ok(vec![S::Eval(E::var("src").method("push", vec![view_elem(&arg(0), i)]))])
        })?);
        let mut merge = vec![
            S::Let("mid".into(), Some(B::Int), min(E::var("i").binary("+", E::var("w")), E::var("n"))),
            S::Let("hi".into(), Some(B::Int), min(E::var("i").binary("+", E::var("w").binary("*", int(2))), E::var("n"))),
            S::Let("l".into(), Some(B::Int), E::var("i")),
            S::Let("r".into(), Some(B::Int), E::var("mid")),
        ];
        merge.push(S::While(
            E::var("l").binary("<", E::var("mid")).binary("&&", E::var("r").binary("<", E::var("hi"))),
            vec![S::If(less, take("r"), Some(take("l")))],
        ));
        merge.push(S::While(E::var("l").binary("<", E::var("mid")), take("l")));
        merge.push(S::While(E::var("r").binary("<", E::var("hi")), take("r")));
        merge.push(S::Assign(E::var("i"), "+=", E::var("w").binary("*", int(2))));
        out.push(S::Let("w".into(), Some(B::Int), int(1)));
        out.push(S::While(
            E::var("w").binary("<", E::var("n")),
            vec![
                S::Let("tmp".into(), array(), E::Array(vec![])),
                S::Let("i".into(), Some(B::Int), int(0)),
                S::While(E::var("i").binary("<", E::var("n")), merge),
                S::Assign(E::var("src"), "=", E::var("tmp")),
                S::Assign(E::var("w"), "*=", int(2)),
            ],
        ));
        out.extend(self.count_up(E::var("n"), |_, k| {
            Ok(vec![S::Assign(view_elem(&arg(0), k.clone()), "=", E::var("src").index(k))])
        })?);
        Ok(out)
    }

    /// `left.cmp(right)` for slices: lexicographic by `Ord::cmp`.
    fn slice_compare(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let t = self.slice_elem(self.inputs[0])?;
        let ordering = self.output;
        let less = self.unit_variant(ordering, "Less")?;
        let greater = self.unit_variant(ordering, "Greater")?;
        let a = view_elem(&arg(0), E::var("i"));
        let b = view_elem(&arg(1), E::var("i"));
        let step = if t.is_integral() || t.is_char() || t.is_bool() {
            let (_, signed) = self.cx.int_width(t);
            let flip = |e: E| if t.is_integral() && !signed && self.cx.int_width(t).0 == 64 {
                e.binary("^", super::consts::int_literal(i64::MIN))
            } else {
                e
            };
            vec![
                S::If(flip(a.clone()).binary("<", flip(b.clone())), vec![S::Return(less.clone())], None),
                S::If(flip(a).binary(">", flip(b)), vec![S::Return(greater.clone())], None),
            ]
        } else {
            let ord = tcx.get_diagnostic_item(rustc_span::Symbol::intern("Ord")).ok_or("no `Ord`")?;
            let cmp = self.trait_method(ord, "cmp")?;
            let cmp = self.resolve(cmp, &[t]);
            let t_ref = Ty::new_imm_ref(tcx, tcx.lifetimes.re_erased, t);
            let ra = self.cx.reference(a, t, false, true)?;
            let rb = self.cx.reference(b, t, false, true)?;
            let c = self.call(cmp, vec![(ra, t_ref), (rb, t_ref)])?;
            let discriminant = self.cx.discriminant_helper(ordering)?;
            let equal = self.variant(ordering, "Equal")?;
            vec![
                S::Let("c".into(), None, c),
                S::If(
                    E::var(discriminant).call(vec![E::var("c")]).binary("!=", self.cx.discriminant_value(ordering, equal)),
                    vec![S::Return(E::var("c"))],
                    None,
                ),
            ]
        };
        let shorter = arg(0).field("len").binary("<", arg(1).field("len")).select(arg(0).field("len"), arg(1).field("len"));
        let mut step = step;
        step.push(increment("i"));
        let equal = self.unit_variant(ordering, "Equal")?;
        Ok(vec![
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
            S::While(E::var("i").binary("<", shorter), step),
            S::If(arg(0).field("len").binary("<", arg(1).field("len")), vec![S::Return(less)], None),
            S::If(arg(0).field("len").binary(">", arg(1).field("len")), vec![S::Return(greater)], None),
            S::Return(equal),
        ])
    }

    /// `run_utf8_validation(v)`: `Ok` for valid UTF-8, else the error at
    /// the first invalid sequence, as `core::str::validations` reports it.
    fn utf8_validation(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let err_variant = self.variant(output, "Err")?;
        let error_ty = self.cx.field_tys(output, Some(err_variant))?[0];
        let length_ty = self.cx.field_tys(error_ty, None)?[1];
        let error = |lx: &mut Self, length: Option<u128>| -> Result<S> {
            let length = lx.option(length_ty, length.map(E::Integer))?;
            let fields = vec![
                (lx.named_field(error_ty, "valid_up_to")?, E::var("i")),
                (lx.named_field(error_ty, "error_len")?, length),
            ];
            let value = E::Construct(lx.cx.struct_class(error_ty)?, fields);
            let field = lx.cx.field_name(output, Some(err_variant), FieldIdx::ZERO);
            Ok(S::Return(E::Construct(lx.cx.variant_class(output, err_variant)?, vec![(field, value)])))
        };
        let int = |v: u128| E::Integer(v);
        let byte = |offset: u128| view_elem(&arg(0), E::var("i").binary("+", int(offset)));
        let between = |e: E, lo: E, hi: E| e.clone().binary(">=", lo).binary("&&", e.binary("<=", hi));
        let missing = |offset: u128| E::var("i").binary("+", int(offset)).binary(">=", E::var("n"));
        let continuation = |offset: u128| between(byte(offset), int(0x80), int(0xbf));
        let width = vec![
            S::Let("w".into(), Some(B::Int), int(0)),
            S::If(between(E::var("b"), int(0xc2), int(0xdf)), vec![S::Assign(E::var("w"), "=", int(2))], None),
            S::If(between(E::var("b"), int(0xe0), int(0xef)), vec![S::Assign(E::var("w"), "=", int(3))], None),
            S::If(between(E::var("b"), int(0xf0), int(0xf4)), vec![S::Assign(E::var("w"), "=", int(4))], None),
        ];
        let bound = |name: &str, first: u128, value: u128| {
            S::If(E::var("b").binary("==", int(first)), vec![S::Assign(E::var(name), "=", int(value))], None)
        };
        let mut multi = width;
        multi.extend([
            S::If(E::var("w").binary("==", int(0)), vec![error(self, Some(1))?], None),
            S::If(missing(1), vec![error(self, None)?], None),
            S::Let("lo".into(), Some(B::Int), int(0x80)),
            S::Let("hi".into(), Some(B::Int), int(0xbf)),
            bound("lo", 0xe0, 0xa0),
            bound("hi", 0xed, 0x9f),
            bound("lo", 0xf0, 0x90),
            bound("hi", 0xf4, 0x8f),
            S::If(E::Not(Box::new(between(byte(1), E::var("lo"), E::var("hi")))), vec![error(self, Some(1))?], None),
            S::If(
                E::var("w").binary(">=", int(3)),
                vec![
                    S::If(missing(2), vec![error(self, None)?], None),
                    S::If(E::Not(Box::new(continuation(2))), vec![error(self, Some(2))?], None),
                ],
                None,
            ),
            S::If(
                E::var("w").binary("==", int(4)),
                vec![
                    S::If(missing(3), vec![error(self, None)?], None),
                    S::If(E::Not(Box::new(continuation(3))), vec![error(self, Some(3))?], None),
                ],
                None,
            ),
            S::Assign(E::var("i"), "+=", E::var("w")),
        ]);
        let ok = self.unit_variant(output, "Ok")?;
        Ok(vec![
            S::Let("n".into(), Some(B::Int), arg(0).field("len")),
            S::Let("i".into(), Some(B::Int), int(0)),
            S::While(
                E::var("i").binary("<", E::var("n")),
                vec![
                    S::Let("b".into(), Some(B::Int), byte(0)),
                    S::If(E::var("b").binary("<", int(0x80)), vec![increment("i")], Some(multi)),
                ],
            ),
            S::Return(ok),
        ])
    }

    fn slice_reverse(&mut self) -> Result<Vec<S>> {
        let at = |i: &str| view_elem(&arg(0), E::var(i));
        Ok(vec![
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
            S::Let("j".into(), Some(B::Int), arg(0).field("len").binary("-", E::Integer(1))),
            S::While(
                E::var("i").binary("<", E::var("j")),
                vec![
                    S::Let("t".into(), None, at("i")),
                    S::Assign(at("i"), "=", at("j")),
                    S::Assign(at("j"), "=", E::var("t")),
                    increment("i"),
                    S::Assign(E::var("j"), "-=", E::Integer(1)),
                ],
            ),
        ])
    }

    /// `slice.split_at_unchecked(mid)`: the views before and after `mid`.
    fn slice_split_at(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let element = self.slice_elem(self.inputs[0])?;
        let base = || arg(0).field("base");
        let start = || arg(0).field("start");
        let left = self.cx.view(element, base(), start(), arg(1))?;
        let right = self.cx.view(element, base(), start().binary("+", arg(1)), arg(0).field("len").binary("-", arg(1)))?;
        let pair = E::Construct(
            self.cx.struct_class(output)?,
            vec![
                (self.cx.field_name(output, None, FieldIdx::ZERO), left),
                (self.cx.field_name(output, None, FieldIdx::from_u32(1)), right),
            ],
        );
        Ok(vec![S::Return(pair)])
    }

    /// `vec![elem; n]`: `n` clones of `elem`, the last being `elem` itself.
    fn vec_from_elem(&mut self) -> Result<Vec<S>> {
        let t = self.type_arg(0);
        let element = self.cx.ty(t)?;
        let mut out = vec![S::Let("r".into(), Some(B::Array(Box::new(element))), E::Array(vec![]))];
        out.extend(self.count_up(arg(1).binary("-", E::Integer(1)), |lx, _| {
            let copy = lx.clone_of(arg(0), t)?;
            Ok(vec![S::Eval(E::var("r").method("push", vec![copy]))])
        })?);
        out.push(S::If(
            arg(1).binary(">", E::Integer(0)),
            vec![S::Eval(E::var("r").method("push", vec![arg(0)]))],
            None,
        ));
        out.push(S::Return(E::var("r")));
        Ok(out)
    }

    /// `a == b` for slices, or a slice and an array (`[T] == [U; N]`).
    fn slice_equal(&mut self) -> Result<Vec<S>> {
        let mut out = Vec::new();
        let mut sides = Vec::new();
        for i in 0..2 {
            let t = self.cx.pointee(self.inputs[i]).map_or(self.inputs[i], |(p, _)| p);
            let (element, view) = match t.kind() {
                &ty::Array(element, n) => {
                    let n = n.try_to_target_usize(self.cx.tcx).ok_or("array length")?;
                    (element, self.cx.view(element, arg(i), E::Integer(0), E::Integer(u128::from(n)))?)
                }
                _ => (self.slice_elem(t)?, arg(i)),
            };
            let name = format!("s{i}");
            out.push(S::Let(name.clone(), None, view));
            sides.push((element, E::var(name)));
        }
        let [(ta, a), (tb, b)] = <[_; 2]>::try_from(sides).map_err(|_| "two sides")?;
        out.push(S::If(
            a.clone().field("len").binary("!=", b.clone().field("len")),
            vec![S::Return(E::Bool(false))],
            None,
        ));
        out.extend(self.count_up(a.clone().field("len"), |lx, i| {
            let same = lx.equal(view_elem(&a, i.clone()), view_elem(&b, i), ta, tb)?;
            Ok(vec![S::If(E::Not(Box::new(same)), vec![S::Return(E::Bool(false))], None)])
        })?);
        out.push(S::Return(E::Bool(true)));
        Ok(out)
    }

    fn subslice(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0])?;
        let view = self.cx.view(element, arg(0).field("base"), arg(0).field("start").binary("+", arg(1)), arg(2))?;
        Ok(vec![S::Return(view)])
    }

    /// `range.get_unchecked(slice)`: the view of `slice[range]`.
    fn range_view(&mut self) -> Result<Vec<S>> {
        let range = self.inputs[0];
        let element = self.slice_elem(self.inputs[1])?;
        let start = arg(0).field(self.cx.field_name(range, None, FieldIdx::ZERO));
        let end = arg(0).field(self.cx.field_name(range, None, FieldIdx::from_u32(1)));
        let base = arg(1).field("base");
        let view = self.cx.view(element, base, arg(1).field("start").binary("+", start.clone()), end.binary("-", start))?;
        Ok(vec![S::Return(view)])
    }

    /// The name of field `name` of struct `t`.
    fn named_field(&self, t: Ty<'tcx>, name: &str) -> Result<String> {
        let ty::Adt(def, _) = t.kind() else {
            return self.cx.error(format!("`{t}` is not a struct"));
        };
        let (index, _) = def
            .non_enum_variant()
            .fields
            .iter_enumerated()
            .find(|(_, f)| f.name.as_str() == name)
            .ok_or_else(|| format!("`{t}` has no field `{name}`"))?;
        Ok(self.cx.field_name(t, None, index))
    }

    /// The encoding (`Ctx::encoded`) of variant `name` of the value it
    /// encodes, holding argument 0.
    fn encode_variant(&mut self, name: &str) -> Result<Vec<S>> {
        let t = self.cx.peel(self.output);
        let variant = self.variant(t, name)?;
        let class = self.cx.variant_class(t, variant)?;
        let mut fields = Vec::new();
        if !self.cx.is_zst(self.inputs[0]) {
            fields.push((self.cx.field_name(t, Some(variant), FieldIdx::ZERO), arg(0)));
        }
        Ok(vec![S::Return(E::Construct(class, fields))])
    }

    /// `repr.data()` and `repr.data_mut()`: the `ErrorData<CustomOwner>` a
    /// `Repr` is, with a reference to the owner's `Custom` in place of the
    /// owner.
    fn io_repr_data(&mut self, mutable: bool) -> Result<Vec<S>> {
        let repr = self.referent(0)?;
        let (pointee, _) = self.cx.pointee(self.inputs[0]).ok_or("`self` is not a pointer")?;
        let data = self.cx.peel(pointee);
        let output = self.output;
        let ty::Adt(def, _) = data.kind() else {
            return self.cx.error(format!("`{data}` is not an enum"));
        };
        let discriminant = self.cx.discriminant_helper(data)?;
        let r = self.fresh("r");
        let mut out = vec![S::Let(r.clone(), None, repr)];
        for (variant, v) in def.variants().iter_enumerated() {
            let narrow = self.cx.narrow_helper(data, variant)?;
            let field_ty = self.cx.field_tys(data, Some(variant))?[0];
            let mut payload = E::var(narrow).call(vec![E::var(&r)]).field(self.cx.field_name(data, Some(variant), FieldIdx::ZERO));
            if v.name.as_str() == "Custom" {
                let mut owner = field_ty;
                while self.cx.pointee(owner).is_none() {
                    let (name, inner) = self.cx.newtype_field(owner).ok_or_else(|| format!("`{owner}` holds no pointer"))?;
                    payload = payload.field(name);
                    owner = inner;
                }
                let (custom, _) = self.cx.pointee(owner).expect("checked above");
                payload = self.cx.reference(payload, custom, mutable, !mutable)?;
            }
            let class = self.cx.variant_class(output, self.variant(output, v.name.as_str())?)?;
            let fields = if self.cx.is_zst(field_ty) {
                vec![]
            } else {
                vec![(self.cx.field_name(output, Some(variant), FieldIdx::ZERO), payload)]
            };
            out.push(S::If(
                E::var(discriminant.clone()).call(vec![E::var(&r)]).binary("==", self.cx.discriminant_value(data, variant)),
                vec![S::Return(E::Construct(class, fields))],
                None,
            ));
        }
        out.push(unreachable_stmt("`ErrorData` has no other variant"));
        Ok(out)
    }

    /// `set_functions(f)`: the store alone. std compares the pointers
    /// first only to skip a store of the same table.
    fn set_os_functions(&mut self) -> Result<Vec<S>> {
        let inner = self.callee("core::io::error::os_functions::set_functions::set_functions_inner")?;
        let call = self.call(inner, vec![(arg(0), self.inputs[0])])?;
        Ok(vec![S::Eval(call)])
    }

    fn once_state_is(&self, state: u128) -> E {
        arg(0).field("state").binary("==", E::Integer(state))
    }

    fn once_new(&mut self, state: u128) -> Result<Vec<S>> {
        Ok(vec![S::Return(self.cx.once(E::Integer(state)))])
    }

    fn once_is_completed(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(self.once_state_is(super::sync::COMPLETE))])
    }

    /// `once.state()`: the state as a `OnceExclusiveState`.
    fn once_state(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let incomplete = self.unit_variant(output, "Incomplete")?;
        let poisoned = self.unit_variant(output, "Poisoned")?;
        let complete = self.unit_variant(output, "Complete")?;
        Ok(vec![
            S::If(self.once_state_is(super::sync::INCOMPLETE), vec![S::Return(incomplete)], None),
            S::If(self.once_state_is(super::sync::POISONED), vec![S::Return(poisoned)], None),
            S::Return(complete),
        ])
    }

    fn once_set_state(&mut self) -> Result<Vec<S>> {
        let state_ty = self.inputs[1];
        let discriminant = self.cx.discriminant_helper(state_ty)?;
        let mut out = Vec::new();
        for (name, state) in [
            ("Incomplete", super::sync::INCOMPLETE),
            ("Poisoned", super::sync::POISONED),
            ("Complete", super::sync::COMPLETE),
        ] {
            let variant = self.variant(state_ty, name)?;
            out.push(S::If(
                E::var(discriminant.clone()).call(vec![arg(1)]).binary("==", self.cx.discriminant_value(state_ty, variant)),
                vec![S::Assign(arg(0).field("state"), "=", E::Integer(state))],
                None,
            ));
        }
        Ok(out)
    }

    /// `once.wait(ignore_poisoning)`: with one thread, nothing else can
    /// complete it.
    fn once_wait(&mut self) -> Result<Vec<S>> {
        Ok(vec![
            S::If(
                self.once_state_is(super::sync::POISONED).binary("&&", E::Not(Box::new(arg(1)))),
                vec![S::Eval(panic("Once instance has previously been poisoned"))],
                None,
            ),
            S::If(
                E::Not(Box::new(self.once_state_is(super::sync::COMPLETE))),
                vec![S::Eval(panic("deadlock: waiting on a Once that only this thread can complete"))],
                None,
            ),
        ])
    }

    /// `once.call(ignore_poisoning, f)`: runs `f` unless complete. The state
    /// is poisoned while `f` runs, as it stays if `f` panics.
    fn once_call(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let (dyn_ty, _) = self.cx.pointee(self.inputs[2]).ok_or("initializer is not a pointer")?;
        let (index, method) = self
            .cx
            .vtable(dyn_ty, dyn_ty)?
            .iter()
            .enumerate()
            .find_map(|(i, e)| match e {
                ty::VtblEntry::Method(m) if tcx.item_name(m.def_id()).as_str() == "call_mut" => Some((i, *m)),
                _ => None,
            })
            .ok_or("initializer has no `call_mut`")?;
        let state_ref = signature(self.cx, method)?.0[1];
        let (state_ty, _) = self.cx.pointee(state_ref).ok_or("`OnceState` is not behind a pointer")?;
        let inner = self.named_field(state_ty, "inner")?;
        let inner_ty = self.cx.field_tys(state_ty, None)?[0];
        let poisoned = self.named_field(inner_ty, "poisoned")?;
        let placeholder = self.cx.placeholder(state_ty, 0)?;
        let reference = self.cx.reference(E::var("st"), state_ty, false, true)?;
        Ok(vec![
            S::If(self.once_state_is(super::sync::COMPLETE), vec![S::Return(E::Null)], None),
            S::If(
                self.once_state_is(super::sync::POISONED).binary("&&", E::Not(Box::new(arg(1)))),
                vec![S::Eval(panic("Once instance has previously been poisoned"))],
                None,
            ),
            S::Let("st".into(), None, placeholder),
            S::Assign(E::var("st").field(inner).field(poisoned), "=", self.once_state_is(super::sync::POISONED)),
            S::Assign(arg(0).field("state"), "=", E::Integer(super::sync::POISONED)),
            S::Eval(arg(2).field(format!("m{index}")).invoke(vec![reference])),
            S::Assign(arg(0).field("state"), "=", E::Integer(super::sync::COMPLETE)),
        ])
    }

    /// `convert_while_ascii(s, convert)`: the converted ASCII prefix of `s`
    /// as a `String`, and the rest of `s`.
    fn convert_while_ascii(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let [string_ty, _] = self.cx.field_tys(output, None)?[..] else {
            return self.cx.error("`convert_while_ascii` returns a pair");
        };
        let byte_ref = self.cx.tcx.types.u8;
        let byte = self.cx.reference(E::var("b"), byte_ref, false, true)?;
        let string = E::Construct(
            self.cx.struct_class(string_ty)?,
            vec![(self.cx.field_name(string_ty, None, FieldIdx::ZERO), E::var("out"))],
        );
        let rest = self.cx.view(
            byte_ref,
            arg(0).field("base"),
            arg(0).field("start").binary("+", E::var("i")),
            arg(0).field("len").binary("-", E::var("i")),
        )?;
        let pair = E::Construct(
            self.cx.struct_class(output)?,
            vec![
                (self.cx.field_name(output, None, FieldIdx::ZERO), string),
                (self.cx.field_name(output, None, FieldIdx::from_u32(1)), rest),
            ],
        );
        Ok(vec![
            S::Let("out".into(), Some(B::Array(Box::new(B::Int))), E::Array(vec![])),
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
            S::While(
                E::var("i").binary("<", arg(0).field("len")),
                vec![
                    S::Let("b".into(), Some(B::Int), view_elem(&arg(0), E::var("i"))),
                    S::If(E::var("b").binary(">", E::Integer(127)), vec![S::Break], None),
                    S::Eval(E::var("out").method("push", vec![arg(1).invoke(vec![byte])])),
                    increment("i"),
                ],
            ),
            S::Return(pair),
        ])
    }

    /// `memchr(x, .., text)` (`memrchr` from the end): the index of the first
    /// (last) byte of `text` equal to a needle.
    fn memchr(&mut self, reverse: bool) -> Result<Vec<S>> {
        let output = self.output;
        let some = self.option(output, Some(E::var("i")))?;
        let none = self.option(output, None)?;
        let text = self.inputs.len() - 1;
        let byte = view_elem(&arg(text), E::var("i"));
        let hit = (1..text)
            .map(|n| byte.clone().binary("==", arg(n)))
            .fold(byte.clone().binary("==", arg(0)), |any, e| any.binary("||", e));
        let found = S::If(hit, vec![S::Return(some)], None);
        let (start, test, step) = if reverse {
            (arg(text).field("len").binary("-", E::Integer(1)), E::var("i").binary(">=", E::Integer(0)), "-=")
        } else {
            (E::Integer(0), E::var("i").binary("<", arg(text).field("len")), "+=")
        };
        Ok(vec![
            S::Let("i".into(), Some(B::Int), start),
            S::While(test, vec![found, S::Assign(E::var("i"), step, E::Integer(1))]),
            S::Return(none),
        ])
    }

    /// `check_range(s, range)`: whether `range` is in bounds and both its
    /// ends are on character boundaries.
    fn str_check_range(&mut self) -> Result<Vec<S>> {
        let range = self.inputs[1];
        let start = || arg(1).field(self.cx.field_name(range, None, FieldIdx::ZERO));
        let end = || arg(1).field(self.cx.field_name(range, None, FieldIdx::from_u32(1)));
        let len = || arg(0).field("len");
        // A byte starts a character unless it is a continuation byte.
        let boundary = |at: E| {
            let byte = view_elem(&arg(0), at);
            byte.clone().binary("<", E::Integer(0x80)).binary("||", byte.binary(">=", E::Integer(0xc0)))
        };
        let at_start = start().binary("==", E::Integer(0)).binary("||", boundary(start()));
        let at_end = end().binary("==", len()).binary("||", boundary(end()));
        Ok(vec![
            S::If(
                start().binary(">", end()).binary("||", end().binary(">", len())),
                vec![S::Return(E::Bool(false))],
                None,
            ),
            S::If(start().binary("==", len()), vec![S::Return(E::Bool(true))], None),
            S::Return(at_start.binary("&&", at_end)),
        ])
    }

    /// `chars.as_str()`: the code of each ASCII character, as bytes.
    fn ascii_as_str(&mut self) -> Result<Vec<S>> {
        let char_ty = self.slice_elem(self.inputs[0])?;
        let discriminant = self.cx.discriminant_helper(char_ty)?;
        let mut out = vec![S::Let("b".into(), Some(B::Array(Box::new(B::Int))), E::Array(vec![]))];
        out.extend(self.count_up(arg(0).field("len"), |_, i| {
            let code = E::var(discriminant.clone()).call(vec![view_elem(&arg(0), i)]);
            Ok(vec![S::Eval(E::var("b").method("push", vec![code]))])
        })?);
        let view = self.cx.view(self.cx.tcx.types.u8, E::var("b"), E::Integer(0), arg(0).field("len"))?;
        out.push(S::Return(view));
        Ok(out)
    }

    fn cursor_copy(&mut self) -> Result<Vec<S>> {
        let element = self.slice_elem(self.inputs[0]).or_else(|_| self.mapped_elem(self.inputs[0]))?;
        let view = self.cx.view(element, arg(0).field("base"), arg(0).field("start"), arg(0).field("len"))?;
        Ok(vec![S::Return(view)])
    }

    fn cursor_next(&mut self) -> Result<Vec<S>> {
        let (mut out, some) = self.cursor_item(arg(0).field("start"))?;
        out.push(S::Assign(arg(0).field("start"), "+=", E::Integer(1)));
        out.push(S::Assign(arg(0).field("len"), "-=", E::Integer(1)));
        out.push(S::Return(some));
        Ok(out)
    }

    fn cursor_next_back(&mut self) -> Result<Vec<S>> {
        let last = arg(0).field("start").binary("+", arg(0).field("len")).binary("-", E::Integer(1));
        let (mut out, some) = self.cursor_item(last)?;
        out.push(S::Assign(arg(0).field("len"), "-=", E::Integer(1)));
        out.push(S::Return(some));
        Ok(out)
    }

    /// Statements returning `None` from an empty cursor `arg(0)`, else
    /// binding the item at index `at` of its base, and the `Some` of it.
    /// The item's pointer reads the index bound here, not the cursor, which
    /// moves on.
    fn cursor_item(&mut self, at: E) -> Result<(Vec<S>, E)> {
        let output = self.output;
        let none = self.option(output, None)?;
        let element = self.mapped_elem(self.inputs[0])?;
        let item = self.item(E::var("b").index(E::var("i")), self.option_payload(output), element)?;
        let some = self.option(output, Some(E::var("x")))?;
        Ok((
            vec![
                S::If(arg(0).field("len").binary("==", E::Integer(0)), vec![S::Return(none)], None),
                S::Let("b".into(), None, arg(0).field("base")),
                S::Let("i".into(), Some(B::Int), at),
                S::Let("x".into(), None, item),
            ],
            some,
        ))
    }

    fn cursor_size_hint(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let class = self.cx.struct_class(output)?;
        let ty::Tuple(items) = output.kind() else {
            return self.cx.error("size_hint returns a tuple");
        };
        let upper = self.option(items[1], Some(arg(0).field("len")))?;
        Ok(vec![S::Return(E::Construct(class, vec![("f0".into(), arg(0).field("len")), ("f1".into(), upper)]))])
    }

    fn cursor_len(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(arg(0).field("len"))])
    }

    fn cursor_get(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let item = self.item(view_elem(&arg(0), arg(1)), self.output, element)?;
        Ok(vec![S::Return(item)])
    }

    /// A boxed array (`Box<MaybeUninit<[T; N]>>`) as a `Vec<T>`: the array.
    fn box_into_vec(&mut self) -> Result<Vec<S>> {
        let (contents, _) = self.cx.pointee(self.inputs[0]).ok_or("box contents")?;
        if !matches!(self.cx.peel(contents).kind(), ty::Array(..)) {
            return self.cx.error(format!("`{contents}` does not wrap an array"));
        }
        Ok(vec![S::Return(arg(0))])
    }

    fn box_new_uninit(&mut self) -> Result<Vec<S>> {
        let (t, _) = self.cx.pointee(self.output).ok_or("box contents")?;
        let value = self.cx.placeholder(t, 0)?;
        if !matches!(self.cx.pointer(t, true), Pointer::Cell) {
            return Ok(vec![S::Return(value)]);
        }
        let reference = self.cx.reference(E::var("s").index(E::Integer(0)), t, true, false)?;
        Ok(vec![S::Let("s".into(), None, E::Array(vec![value])), S::Return(reference)])
    }

    fn box_new(&mut self) -> Result<Vec<S>> {
        let t = self.type_arg(0);
        if !matches!(self.cx.pointer(t, true), Pointer::Cell) {
            return Ok(vec![S::Return(arg(0))]);
        }
        let reference = self.cx.reference(E::var("s").index(E::Integer(0)), t, true, false)?;
        Ok(vec![S::Let("s".into(), None, E::Array(vec![arg(0)])), S::Return(reference)])
    }

    /// The value behind pointer `p` to a `t`, as a new value: a pointer
    /// object's referent, or a shallow copy of an object.
    fn take_from(&mut self, p: E, t: Ty<'tcx>) -> Result<E> {
        match self.cx.pointer(t, true) {
            Pointer::Cell => Ok(p.field("get").invoke(vec![])),
            _ if self.cx.is_aggregate(t) => self.cx.duplicate(p, t),
            _ => Ok(p),
        }
    }

    /// Stores `value` through pointer `p` to a `t`.
    fn put(&mut self, p: E, value: E, t: Ty<'tcx>) -> Result<S> {
        match self.cx.pointer(t, true) {
            Pointer::Cell => Ok(S::Eval(p.field("set").invoke(vec![value]))),
            _ if self.cx.is_aggregate(t) => {
                let helper = self.cx.assign_helper(t)?;
                Ok(S::Eval(E::var(helper).call(vec![p, value])))
            }
            _ => self.cx.error(format!("store through a pointer to `{t}`")),
        }
    }

    fn mem_replace(&mut self) -> Result<Vec<S>> {
        let t = self.type_arg(0);
        if self.cx.is_zst(t) {
            return Ok(vec![S::Return(E::Null)]);
        }
        let old = self.take_from(arg(0), t)?;
        Ok(vec![S::Let("old".into(), None, old), self.put(arg(0), arg(1), t)?, S::Return(E::var("old"))])
    }

    fn mem_swap(&mut self) -> Result<Vec<S>> {
        let t = self.type_arg(0);
        if self.cx.is_zst(t) {
            return Ok(vec![]);
        }
        let old = self.take_from(arg(0), t)?;
        let other = self.take_from(arg(1), t)?;
        Ok(vec![
            S::Let("old".into(), None, old),
            S::Let("other".into(), None, other),
            self.put(arg(0), E::var("other"), t)?,
            self.put(arg(1), E::var("old"), t)?,
        ])
    }

    fn ptr_read(&mut self) -> Result<Vec<S>> {
        let t = self.type_arg(0);
        if self.cx.is_zst(t) {
            return Ok(vec![S::Return(E::Null)]);
        }
        Ok(vec![S::Return(self.take_from(arg(0), t)?)])
    }

    fn ptr_write(&mut self) -> Result<Vec<S>> {
        let t = self.type_arg(0);
        if self.cx.is_zst(t) {
            return Ok(vec![]);
        }
        Ok(vec![self.put(arg(0), arg(1), t)?])
    }
}
