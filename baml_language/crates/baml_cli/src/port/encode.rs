//! DefIds and interned types are session-local. Concrete types and items
//! cross rustc sessions as stable definition hashes in a token stream:
//! primitives by name, `&`/`&mut` then the referent, `[]` then the element,
//! `[N` then the element, `(N` then N items, `A:krate.item:N` then N args,
//! and `'` for an erased lifetime.
use hir::def_id::{DefId, LOCAL_CRATE};
use rustc_hashes::Hash64;
use rustc_middle::ty::{self, GenericArg, GenericArgKind, Ty, TyCtxt};
use rustc_span::def_id::DefPathHash;

use crate::Result;

pub fn def(tcx: TyCtxt<'_>, id: DefId) -> String {
    let hash = tcx.def_path_hash(id);
    format!(
        "{:x}.{:x}",
        hash.stable_crate_id().as_u64(),
        hash.local_hash().as_u64()
    )
}

pub fn def_id(tcx: TyCtxt<'_>, text: &str) -> Result<DefId> {
    let invalid = || format!("invalid item encoding `{text}`");
    let (krate, item) = text.split_once('.').ok_or_else(invalid)?;
    let krate = u64::from_str_radix(krate, 16).map_err(|_| invalid())?;
    let item = u64::from_str_radix(item, 16).map_err(|_| invalid())?;
    let cnum = std::iter::once(LOCAL_CRATE)
        .chain(tcx.crates(()).iter().copied())
        .find(|&c| tcx.stable_crate_id(c).as_u64() == krate)
        .ok_or_else(|| format!("crate of `{text}` is not visible in this session"))?;
    tcx.def_path_hash_to_def_id(DefPathHash::new(
        tcx.stable_crate_id(cnum),
        Hash64::new(item),
    ))
    .ok_or_else(invalid)
}

pub fn ty<'tcx>(tcx: TyCtxt<'tcx>, t: Ty<'tcx>) -> Result<String> {
    let mut out = Vec::new();
    write_ty(tcx, t, &mut out)?;
    Ok(out.join(" "))
}

pub fn args<'tcx>(tcx: TyCtxt<'tcx>, args: &[GenericArg<'tcx>]) -> Result<String> {
    let mut out = vec![args.len().to_string()];
    for arg in args {
        write_arg(tcx, *arg, &mut out)?;
    }
    Ok(out.join(" "))
}

pub fn decode_ty<'tcx>(tcx: TyCtxt<'tcx>, text: &str) -> Result<Ty<'tcx>> {
    let mut tokens = text.split(' ');
    let t = read_ty(tcx, &mut tokens)?;
    if tokens.next().is_some() {
        return Err(format!("trailing type encoding in `{text}`"));
    }
    Ok(t)
}

pub fn decode_args<'tcx>(tcx: TyCtxt<'tcx>, text: &str) -> Result<Vec<GenericArg<'tcx>>> {
    let mut tokens = text.split(' ');
    let args = read_args(tcx, &mut tokens)?;
    if tokens.next().is_some() {
        return Err(format!("trailing argument encoding in `{text}`"));
    }
    Ok(args)
}

/// A short identifier for an encoding. FNV-1a, so every session and every
/// build derives the same name for the same type.
pub fn digest(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:x}")
}

fn write_arg<'tcx>(tcx: TyCtxt<'tcx>, arg: GenericArg<'tcx>, out: &mut Vec<String>) -> Result<()> {
    match arg.kind() {
        GenericArgKind::Lifetime(_) => out.push("'".into()),
        GenericArgKind::Type(t) => write_ty(tcx, t, out)?,
        GenericArgKind::Const(c) => {
            return Err(format!("unsupported cross-session const argument `{c}`"));
        }
    }
    Ok(())
}

fn write_ty<'tcx>(tcx: TyCtxt<'tcx>, t: Ty<'tcx>, out: &mut Vec<String>) -> Result<()> {
    match t.kind() {
        ty::Bool => out.push("bool".into()),
        ty::Char => out.push("char".into()),
        ty::Str => out.push("str".into()),
        ty::Never => out.push("!".into()),
        ty::Int(i) => out.push(i.name_str().into()),
        ty::Uint(u) => out.push(u.name_str().into()),
        ty::Float(f) => out.push(f.name_str().into()),
        ty::Ref(_, inner, m) => {
            out.push(if m.is_mut() { "&mut" } else { "&" }.into());
            write_ty(tcx, *inner, out)?;
        }
        ty::Slice(elem) => {
            out.push("[]".into());
            write_ty(tcx, *elem, out)?;
        }
        ty::Array(elem, len) => {
            let len = len
                .try_to_target_usize(tcx)
                .ok_or_else(|| format!("unsupported cross-session array length in `{t}`"))?;
            out.push(format!("[{len}"));
            write_ty(tcx, *elem, out)?;
        }
        ty::Tuple(items) => {
            out.push(format!("({}", items.len()));
            for item in items.iter() {
                write_ty(tcx, item, out)?;
            }
        }
        ty::Adt(adt, args) => {
            out.push(format!("A:{}:{}", def(tcx, adt.did()), args.len()));
            for arg in args.iter() {
                write_arg(tcx, arg, out)?;
            }
        }
        _ => return Err(format!("unsupported cross-session type `{t}`")),
    }
    Ok(())
}

fn read_args<'tcx, 'a>(
    tcx: TyCtxt<'tcx>,
    tokens: &mut impl Iterator<Item = &'a str>,
) -> Result<Vec<GenericArg<'tcx>>> {
    let count: usize = tokens
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or("invalid argument count")?;
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        args.push(read_arg(tcx, tokens)?);
    }
    Ok(args)
}

fn read_arg<'tcx, 'a>(
    tcx: TyCtxt<'tcx>,
    tokens: &mut (impl Iterator<Item = &'a str> + ?Sized),
) -> Result<GenericArg<'tcx>> {
    let head = tokens.next().ok_or("truncated argument encoding")?;
    if head == "'" {
        return Ok(tcx.lifetimes.re_erased.into());
    }
    Ok(read_ty_from(tcx, head, tokens)?.into())
}

fn read_ty<'tcx, 'a>(
    tcx: TyCtxt<'tcx>,
    tokens: &mut (impl Iterator<Item = &'a str> + ?Sized),
) -> Result<Ty<'tcx>> {
    let head = tokens.next().ok_or("truncated type encoding")?;
    read_ty_from(tcx, head, tokens)
}

fn read_ty_from<'tcx, 'a>(
    tcx: TyCtxt<'tcx>,
    head: &'a str,
    tokens: &mut (impl Iterator<Item = &'a str> + ?Sized),
) -> Result<Ty<'tcx>> {
    let types = &tcx.types;
    let erased = tcx.lifetimes.re_erased;
    Ok(match head {
        "bool" => types.bool,
        "char" => types.char,
        "str" => types.str_,
        "!" => types.never,
        "i8" => types.i8,
        "i16" => types.i16,
        "i32" => types.i32,
        "i64" => types.i64,
        "i128" => types.i128,
        "isize" => types.isize,
        "u8" => types.u8,
        "u16" => types.u16,
        "u32" => types.u32,
        "u64" => types.u64,
        "u128" => types.u128,
        "usize" => types.usize,
        "f32" => types.f32,
        "f64" => types.f64,
        "&" => Ty::new_imm_ref(tcx, erased, read_ty(tcx, tokens)?),
        "&mut" => Ty::new_mut_ref(tcx, erased, read_ty(tcx, tokens)?),
        "[]" => Ty::new_slice(tcx, read_ty(tcx, tokens)?),
        token if let Some(len) = token.strip_prefix('[') => {
            let len = len.parse().map_err(|_| "invalid array length")?;
            Ty::new_array(tcx, read_ty(tcx, tokens)?, len)
        }
        token if let Some(count) = token.strip_prefix('(') => {
            let count: usize = count.parse().map_err(|_| "invalid tuple arity")?;
            let mut items = Vec::with_capacity(count);
            for _ in 0..count {
                items.push(read_ty(tcx, tokens)?);
            }
            Ty::new_tup(tcx, &items)
        }
        token if let Some(rest) = token.strip_prefix("A:") => {
            let (item, count) = rest.rsplit_once(':').ok_or("invalid ADT encoding")?;
            let count: usize = count.parse().map_err(|_| "invalid ADT arity")?;
            let id = def_id(tcx, item)?;
            let mut args = Vec::with_capacity(count);
            for _ in 0..count {
                args.push(read_arg(tcx, tokens)?);
            }
            Ty::new_adt(tcx, tcx.adt_def(id), tcx.mk_args(&args))
        }
        token => return Err(format!("invalid type token `{token}`")),
    })
}
