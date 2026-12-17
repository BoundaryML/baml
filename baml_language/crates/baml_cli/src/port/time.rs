//! `std::time::Instant` and `Duration` as `baml.time.Instant` and
//! `baml.time.Duration`. Both BAML classes are immutable: every operation
//! builds a new value, so sharing one is copying it, as for the Rust `Copy`
//! types. A BAML duration counts nanoseconds in a `bigint`, which holds every
//! Rust duration exactly.
use hir::def_id::DefId;
use rustc_middle::ty::{TyCtxt, fast_reject::SimplifiedType};
use rustc_span::{Span, Symbol, sym};

use crate::{
    Lower, Result,
    builtins::{Adt, Builtin, Builtins},
    ir::{Expr, Kind, Type},
};

pub const INSTANT: &str = "baml.time.Instant";
pub const DURATION: &str = "baml.time.Duration";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TimeOp {
    Now,
    Elapsed,
    DurationZero,
    DurationNew,
    FromSecs,
    FromMillis,
    FromMicros,
    FromNanos,
    AsSecs,
    SubsecNanos,
    SubsecMicros,
    SubsecMillis,
}

pub fn register(tcx: TyCtxt<'_>, ids: &mut Builtins) {
    let inherent = |ids: &mut Builtins, owner: DefId, methods: &[(&str, TimeOp)]| {
        for &imp in tcx.inherent_impls(owner) {
            for &(name, op) in methods {
                if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                    ids.calls.insert(id, Builtin::Time(op));
                }
            }
        }
    };
    if let Some(instant) = tcx.get_diagnostic_item(Symbol::intern("Instant")) {
        ids.types.insert(instant, Adt::Instant);
        inherent(
            ids,
            instant,
            &[("now", TimeOp::Now), ("elapsed", TimeOp::Elapsed)],
        );
    }
    let Some(duration) = tcx.get_diagnostic_item(Symbol::intern("Duration")) else {
        return;
    };
    ids.types.insert(duration, Adt::Duration);
    inherent(
        ids,
        duration,
        &[
            ("new", TimeOp::DurationNew),
            ("from_secs", TimeOp::FromSecs),
            ("from_millis", TimeOp::FromMillis),
            ("from_micros", TimeOp::FromMicros),
            ("from_nanos", TimeOp::FromNanos),
            ("as_secs", TimeOp::AsSecs),
            ("subsec_nanos", TimeOp::SubsecNanos),
            ("subsec_micros", TimeOp::SubsecMicros),
            ("subsec_millis", TimeOp::SubsecMillis),
        ],
    );
    if let Some(default) = tcx.get_diagnostic_item(sym::Default)
        && let Some(impls) = tcx
            .trait_impls_of(default)
            .non_blanket_impls()
            .get(&SimplifiedType::Adt(duration))
    {
        for &imp in impls {
            if let Some(id) = associated(tcx, imp, Symbol::intern("default")) {
                ids.calls.insert(id, Builtin::Time(TimeOp::DurationZero));
            }
        }
    }
}

fn associated(tcx: TyCtxt<'_>, owner: DefId, name: Symbol) -> Option<DefId> {
    tcx.associated_items(owner)
        .in_definition_order()
        .find(|item| item.opt_name() == Some(name))
        .map(|item| item.def_id)
}

fn duration_type() -> Type {
    Type::Named(DURATION.into())
}

fn int(value: u128) -> Expr {
    Expr {
        ty: Type::Int,
        kind: Kind::Integer(value),
    }
}

fn method(receiver: Expr, name: &'static str, args: Vec<Expr>, ty: Type) -> Expr {
    Expr {
        ty,
        kind: Kind::Method(Box::new(receiver), name, args),
    }
}

fn duration_from(unit: &'static str, value: Expr) -> Expr {
    Expr {
        ty: duration_type(),
        kind: Kind::StaticCall(DURATION, unit, vec![value]),
    }
}

/// The count of whole `unit`s in a duration, as an `int`.
fn whole(duration: Expr, unit: &'static str) -> Expr {
    let count = method(duration, unit, vec![], Type::Named("bigint".into()));
    method(count, "to_int", vec![], Type::Int)
}

/// The part of a duration below one second, in `per_second` units.
fn subsecond(duration: Expr, per_second: u128) -> Expr {
    let part = Expr {
        ty: duration_type(),
        kind: Kind::Binary(
            "%",
            Box::new(duration),
            Box::new(duration_from("from_seconds", int(1))),
        ),
    };
    let nanos = whole(part, "to_nanoseconds");
    if per_second == 1_000_000_000 {
        return nanos;
    }
    Expr {
        ty: Type::Int,
        kind: Kind::Binary(
            "/",
            Box::new(nanos),
            Box::new(int(1_000_000_000 / per_second)),
        ),
    }
}

impl<'tcx> Lower<'_, 'tcx> {
    pub(crate) fn time_call(
        &self,
        op: TimeOp,
        args: &[&hir::Expr<'_>],
        span: Span,
    ) -> Result<Kind> {
        let mut values = args
            .iter()
            .map(|arg| self.expr(arg))
            .collect::<Result<Vec<_>>>()?
            .into_iter();
        let mut next = || {
            values
                .next()
                .ok_or_else(|| self.error(span, "time arguments"))
        };
        let lowered = match op {
            TimeOp::Now => Expr {
                ty: Type::Named(INSTANT.into()),
                kind: Kind::StaticCall(INSTANT, "now", vec![]),
            },
            TimeOp::Elapsed => method(next()?, "elapsed", vec![], duration_type()),
            TimeOp::DurationZero => duration_from("from_nanoseconds", int(0)),
            TimeOp::DurationNew => {
                let seconds = duration_from("from_seconds", next()?);
                let nanos = duration_from("from_nanoseconds", next()?);
                Expr {
                    ty: duration_type(),
                    kind: Kind::Binary("+", Box::new(seconds), Box::new(nanos)),
                }
            }
            TimeOp::FromSecs => duration_from("from_seconds", next()?),
            TimeOp::FromMillis => duration_from("from_milliseconds", next()?),
            TimeOp::FromMicros => duration_from("from_microseconds", next()?),
            TimeOp::FromNanos => duration_from("from_nanoseconds", next()?),
            TimeOp::AsSecs => whole(next()?, "to_seconds"),
            TimeOp::SubsecNanos => subsecond(next()?, 1_000_000_000),
            TimeOp::SubsecMicros => subsecond(next()?, 1_000_000),
            TimeOp::SubsecMillis => subsecond(next()?, 1_000),
        };
        Ok(lowered.kind)
    }

    /// The nanosecond count a time value of the ADT `t` orders and compares
    /// by, when `t` is `Instant` or `Duration`.
    pub(crate) fn time_key(&self, t: rustc_middle::ty::Ty<'tcx>, value: Expr) -> Option<Expr> {
        let rustc_middle::ty::Adt(def, _) = t.peel_refs().kind() else {
            return None;
        };
        let accessor = match self.builtins.types.get(&def.did())? {
            Adt::Duration => "to_nanoseconds",
            Adt::Instant => "to_timestamp_nanoseconds",
            _ => return None,
        };
        Some(method(value, accessor, vec![], Type::Named("bigint".into())))
    }

    /// `a op b` between two `Instant`s or two `Duration`s: comparisons by
    /// their nanosecond counts, and the sums and differences BAML defines
    /// for the same pairs of types.
    pub(crate) fn time_binary(
        &self,
        op: hir::BinOpKind,
        a: &hir::Expr<'_>,
        b: &hir::Expr<'_>,
    ) -> Result<Option<Kind>> {
        use hir::BinOpKind::{Add, Eq, Ge, Gt, Le, Lt, Ne};
        let lhs = self.specialize(self.types.expr_ty(a), a.span)?;
        let rhs = self.specialize(self.types.expr_ty(b), b.span)?;
        let kind_of = |t: rustc_middle::ty::Ty<'tcx>| match t.peel_refs().kind() {
            rustc_middle::ty::Adt(def, _) => self.builtins.types.get(&def.did()).copied(),
            _ => None,
        };
        let (Some(left), Some(right)) = (kind_of(lhs), kind_of(rhs)) else {
            return Ok(None);
        };
        if !matches!(left, Adt::Duration | Adt::Instant) {
            return Ok(None);
        }
        match op {
            Eq | Ne | Lt | Le | Gt | Ge if left == right => {
                let (Some(x), Some(y)) = (
                    self.time_key(lhs, self.expr(a)?),
                    self.time_key(rhs, self.expr(b)?),
                ) else {
                    return Ok(None);
                };
                Ok(Some(Kind::Binary(op.as_str(), Box::new(x), Box::new(y))))
            }
            // Rust panics where a sum overflows its `u64` seconds; BAML's
            // exact sum does not, which only differs past 584 billion years.
            Add if right == Adt::Duration => Ok(Some(Kind::Binary(
                "+",
                Box::new(self.expr(a)?),
                Box::new(self.expr(b)?),
            ))),
            _ => Ok(None),
        }
    }

    /// `place += value` on a `Duration` place, re-reading a place whose
    /// evaluation has no effects.
    pub(crate) fn time_assign_op(
        &self,
        op: hir::AssignOpKind,
        place: &hir::Expr<'_>,
        value: &hir::Expr<'_>,
    ) -> Result<Option<crate::ir::Stmt>> {
        let binary = match op {
            hir::AssignOpKind::AddAssign => hir::BinOpKind::Add,
            _ => return Ok(None),
        };
        let Some(sum) = self.time_binary(binary, place, value)? else {
            return Ok(None);
        };
        if !self.pure_place(place) {
            return Err(self.error(place.span, "compound assignment to an impure place"));
        }
        let target = self.expr(place)?;
        Ok(Some(crate::ir::Stmt::Assign(
            Expr {
                ty: target.ty.clone(),
                kind: target.kind,
            },
            Expr {
                ty: duration_type(),
                kind: sum,
            },
        )))
    }
}
