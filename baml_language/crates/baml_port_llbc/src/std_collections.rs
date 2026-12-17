//! `HashMap`, `BTreeMap`, `HashSet` and `BTreeSet` as BAML maps; a set maps
//! each member to `true`. A BAML map keeps insertion order, so iterating a
//! `BTree` collection sorts its keys first.

use crate::cx::Adt;
use crate::ir::{Expr, Lit, Op, Origin, Stmt};
use crate::lower::{Lower, big};
use crate::std_path::holds_path;
use crate::std_table::{Mapped, gives_copy, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{FieldId, FnPtr, FnPtrKind, GenericArgs, Ty, TyKind};

fn kv(t: B) -> Option<(B, B)> {
    match t {
        B::Map(k, v) => Some((*k, *v)),
        _ => None,
    }
}

/// Whether BAML orders keys of type `t` as Rust does.
fn sortable(t: &B) -> bool {
    matches!(t, B::Int | B::BigInt | B::String | B::Bool)
}

fn is_list(t: &B) -> bool {
    matches!(t, B::Array(item) if sortable(item))
}

/// The list `items` in the order Rust gives its items, of type `t`.
fn sorted_items(l: &Lower, items: Expr, t: &B) -> Option<Expr> {
    match t {
        t if sortable(t) => Some(items.method("sort", vec![])),
        B::Array(item) if sortable(item) => {
            Some(rstd(l, "sorted_lists", vec![(**item).clone()], vec![items]))
        }
        _ => None,
    }
}

/// The entries of `map`, whose keys a method of the crate's own orders.
fn entries_by_key(l: &mut Lower, map: Expr, t: &Ty) -> Option<Expr> {
    let r = match t.kind() {
        TyKind::Ref(_, t, _) => return entries_by_key(l, map, t),
        TyKind::Adt(r) => r,
        _ => return None,
    };
    let key = r.generics.types.iter().next()?.clone();
    let cmp = l.cx.key_order(&key)?;
    let a = l.fresh(Some("a".into()), key.clone(), Origin::Lambda);
    let b = l.fresh(Some("b".into()), key, Origin::Lambda);
    let f = FnPtr::new(FnPtrKind::Fun(cmp), GenericArgs::empty());
    let order = l.local_call(cmp, &f, vec![Expr::Local(a), Expr::Local(b)]);
    let by = Expr::Lambda(
        vec![a, b],
        B::Named("baml.ops.Ordering".into()),
        vec![Stmt::Tail(order)],
    );
    let (k, v) = kv(l.ty(t))?;
    Some(rstd(l, "entries_by_key", vec![k, v], vec![map, by]))
}

/// The `keys` or `values` of `map` as a list, in key order when `sorted`.
fn members(l: &mut Lower, which: &str, map: Expr, sorted: bool, t: &Ty) -> Option<Expr> {
    let ty = &l.ty(t);
    if !sorted {
        return Some(map.method(which, vec![]).method("collect", vec![]));
    }
    let (key, value) = kv(ty.clone())?;
    if which == "keys" && is_list(&key) {
        return sorted_items(
            l,
            map.method("keys", vec![]).method("collect", vec![]),
            &key,
        );
    }
    if !sortable(&key) {
        let entries = entries_by_key(l, map, t)?;
        return Some(rstd(
            l,
            &format!("{which}_of"),
            vec![key, value],
            vec![entries],
        ));
    }
    let sorted = format!("sorted_{which}");
    Some(rstd(l, &sorted, vec![key, value], vec![map]))
}

/// Whether the map or set `t`, or one it refers to, has keys that are paths.
/// Rust compares those by component, and a BAML map as text.
pub(crate) fn keyed_by_path(l: &Lower, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => keyed_by_path(l, t),
        TyKind::Adt(r) => r
            .generics
            .types
            .iter()
            .next()
            .is_some_and(|t| holds_path(l.cx, t)),
        _ => false,
    }
}

/// The entries of `map`, of type `t`, as a list of pairs.
fn entries(l: &mut Lower, map: Expr, sorted: bool, t: &Ty) -> Option<Expr> {
    if !sorted {
        return Some(map.method("entries", vec![]).method("collect", vec![]));
    }
    let (key, value) = kv(l.ty(t))?;
    if let B::Array(item) = &key
        && sortable(item)
    {
        let targs = vec![(**item).clone(), value];
        return Some(rstd(l, "list_entries", targs, vec![map]));
    }
    if !sortable(&key) {
        return entries_by_key(l, map, t);
    }
    Some(rstd(l, "sorted_entries", vec![key, value], vec![map]))
}

/// What iterating `it`, a map or a set of type `t`, gives, as a list.
pub(crate) fn items(l: &mut Lower, it: Expr, t: &Ty) -> Option<Expr> {
    let of = crate::std_table::peeled(t);
    let TyKind::Adt(r) = of.kind() else {
        return None;
    };
    let sorted = l.cx.item_key(r.id).contains("::btree::");
    if keyed_by_path(l, of) {
        None
    } else if crate::std_table::is_set(l, of) {
        members(l, "keys", it, sorted, of)
    } else {
        entries(l, it, sorted, of)
    }
}

fn default_value(t: &B) -> Option<Expr> {
    match t {
        B::Tuple(ts) => Some(Expr::Tuple(
            ts.iter().map(default_value).collect::<Option<_>>()?,
        )),
        t => crate::passes::default_value(t),
    }
}

/// Makes the key that `args` look up in a map one of the map's own, when it
/// is given as what a local type of one field borrows as. Rust has both hash
/// and compare alike.
fn own_key(l: &Lower, args: &mut [Expr], tys: &[Ty]) {
    let (Some(map), Some(given)) = (tys.first(), tys.get(1)) else {
        return;
    };
    let TyKind::Adt(map) = crate::std_table::peeled(map).kind() else {
        return;
    };
    let Some(TyKind::Adt(own)) = map.generics.types.iter().next().map(Ty::kind) else {
        return;
    };
    let given = crate::std_table::peeled(given);
    if !matches!(l.cx.adt(own), Adt::Struct(_))
        || matches!(given.kind(), TyKind::Adt(r) if r.id == own.id)
    {
        return;
    }
    let mut fields = l.cx.field_tys(own.id);
    let (Some(field), None) = (fields.next(), fields.next()) else {
        return;
    };
    if l.ty(field) == l.ty(given) {
        let name = l.cx.field_name(own.id, None, FieldId::new(0));
        let of = l.ty(&TyKind::Adt(own.clone()).into_ty());
        args[1] = Expr::Construct(of, vec![(name, take(args, 1))]);
    }
}

/// A method of `Entry`, whose `args` start with one.
fn entry(
    l: &mut Lower,
    method: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let B::Apply(_, targs) = l.ty(tys.first()?) else {
        return None;
    };
    let e = match method {
        "key" => return Some(Mapped::Expr(take(args, 0).field("key"))),
        "and_modify" => rstd(l, "entry_and_modify", targs, std::mem::take(args)),
        "or_insert" | "or_insert_with" | "or_insert_with_key" | "or_default" => {
            if method == "or_default" {
                args.push(default_value(targs.get(1)?)?);
            }
            let f = if method == "or_default" {
                "entry_or_insert".into()
            } else {
                format!("entry_{method}")
            };
            let place = args[0].clone();
            let value = rstd(l, &f, targs, std::mem::take(args));
            if l.cx.copied_target(dest).is_some() {
                let key = place.clone().field("key");
                let slot = Expr::Index(Box::new(place.field("map")), Box::new(key));
                return Some(Mapped::Place(vec![Stmt::Expr(value)], slot));
            }
            value
        }
        _ => return None,
    };
    Some(Mapped::Expr(e))
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let (owner, method) = key.rsplit_once("::")?;
    let owner = owner.rsplit([' ', '&']).next().unwrap_or(owner);
    if owner == "Entry" {
        return entry(l, method, args, tys, dest);
    }
    if !matches!(owner, "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet") {
        return None;
    }
    let set = owner.ends_with("Set");
    let sorted = owner.starts_with("BTree");
    let map_ty = tys.first().map_or(B::Unknown, |t| l.ty(t));
    if keyed_by_path(l, tys.first().unwrap_or(dest)) && !matches!(method, "len" | "is_empty") {
        return None;
    }
    if matches!(
        method,
        "contains_key" | "contains" | "index" | "get" | "get_mut" | "remove"
    ) {
        own_key(l, args, tys);
    }
    // BAML's `get` doesn't tell an absent key from one whose value is null.
    let nullable = matches!(&map_ty, B::Map(_, v) if matches!(**v, B::Optional(_) | B::Null));
    let e = match method {
        "new" | "with_capacity" | "default" => {
            let (k, v) = kv(l.ty(dest))?;
            rstd(l, "map_new", vec![k, v], vec![])
        }
        "len" => big(take(args, 0).method("length", vec![])),
        "is_empty" => Expr::bin("==", take(args, 0).method("length", vec![]), Expr::int(0)),
        "contains_key" | "contains" => {
            let m = take(args, 0);
            m.method("has", vec![take(args, 1)])
        }
        "index" if !set => {
            let m = take(args, 0);
            Expr::Index(Box::new(m), Box::new(take(args, 1)))
        }
        "entry" => {
            let (k, v) = kv(map_ty)?;
            rstd(l, "entry", vec![k, v], std::mem::take(args))
        }
        "get_mut" if !set && !nullable && gives_copy(l, dest) => {
            let m = take(args, 0);
            let (TyKind::Ref(_, t, _), B::Int | B::BigInt | B::Bool | B::String) =
                (tys.get(1)?.kind(), l.ty(tys.get(1)?))
            else {
                return None;
            };
            let at = l.fresh(Some("key".into()), t.clone(), Origin::Temp);
            let found = m.method("get", vec![Expr::Local(at)]);
            return Some(Mapped::Place(vec![Stmt::Set(at, take(args, 1))], found));
        }
        "get" | "get_mut" if !set && !nullable => {
            let m = take(args, 0);
            m.method("get", vec![take(args, 1)])
        }
        "insert" if set => {
            let m = take(args, 0);
            let k = take(args, 1);
            Expr::bin(
                "==",
                m.method("set", vec![k, Expr::Lit(Lit::Bool(true))]),
                Expr::null(),
            )
        }
        "insert" => {
            let m = take(args, 0);
            let k = take(args, 1);
            m.method("set", vec![k, take(args, 2)])
        }
        "remove" if set => {
            let m = take(args, 0);
            Expr::bin("!=", m.method("delete", vec![take(args, 1)]), Expr::null())
        }
        "remove" if !nullable => {
            let m = take(args, 0);
            m.method("delete", vec![take(args, 1)])
        }
        "union" | "intersection" | "difference" | "symmetric_difference" if set => {
            let (k, _) = kv(map_ty)?;
            if sorted && !sortable(&k) && !is_list(&k) {
                return None;
            }
            let both = vec![take(args, 0), take(args, 1)];
            let items = rstd(l, &format!("set_{method}"), vec![k.clone()], both);
            if sorted {
                sorted_items(l, items, &k)?
            } else {
                items
            }
        }
        "is_subset" | "is_superset" | "is_disjoint" if set => {
            let (k, _) = kv(map_ty)?;
            rstd(l, &format!("set_{method}"), vec![k], std::mem::take(args))
        }
        "clear" => {
            return Some(Mapped::Stmts(vec![Stmt::Expr(
                take(args, 0).method("clear", vec![]),
            )]));
        }
        "extend" => {
            let m = take(args, 0);
            let more = take(args, 1);
            let more = match l.ty(tys.get(1)?) {
                B::Array(_) => more,
                B::Map(..) if set => more.method("keys", vec![]).method("collect", vec![]),
                B::Map(..) => more.method("entries", vec![]).method("collect", vec![]),
                _ => return None,
            };
            let (k, v) = kv(map_ty)?;
            let (f, targs) = if set {
                ("set_extend", vec![k])
            } else {
                ("map_extend", vec![k, v])
            };
            let extend = rstd(l, f, targs, vec![m, more]);
            return Some(Mapped::Stmts(vec![Stmt::Expr(extend)]));
        }
        "keys" | "into_keys" => members(l, "keys", take(args, 0), sorted, tys.first()?)?,
        "iter" if set => members(l, "keys", take(args, 0), sorted, tys.first()?)?,
        "into_iter" if set => {
            let items = members(l, "keys", take(args, 0), sorted, tys.first()?)?;
            Expr::Op(Op::IntoIter, vec![items])
        }
        "values" | "into_values" | "values_mut" => {
            members(l, "values", take(args, 0), sorted, tys.first()?)?
        }
        "iter" | "iter_mut" => entries(l, take(args, 0), sorted, tys.first()?)?,
        "into_iter" => {
            let items = entries(l, take(args, 0), sorted, tys.first()?)?;
            Expr::Op(Op::IntoIter, vec![items])
        }
        "first" | "last" if set && sorted => {
            let (k, _) = kv(map_ty)?;
            let at = Expr::int(if method == "first" { 0 } else { -1 });
            if matches!(k, B::Optional(_) | B::Null) {
                return None;
            }
            members(l, "keys", take(args, 0), true, tys.first()?)?.method("at", vec![at])
        }
        "first_key_value" | "last_key_value" if sorted => {
            let at = Expr::int(if method == "first_key_value" { 0 } else { -1 });
            entries(l, take(args, 0), true, tys.first()?)?.method("at", vec![at])
        }
        _ => return None,
    };
    Some(Mapped::Expr(e))
}
