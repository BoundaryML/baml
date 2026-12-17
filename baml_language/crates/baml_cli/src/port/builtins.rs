//! Resolve compiler identities once per rustc session. Display paths are not
//! identities: the same item can be printed through different re-exports.
use std::collections::HashMap;

use hir::{attrs::lang_items::LangItem, def::DefKind, def_id::{DefId, LOCAL_CRATE}};
use rustc_middle::ty::{FloatTy, TyCtxt, fast_reject::SimplifiedType};
use rustc_span::{Span, Symbol, sym};

use crate::neon::Neon;
use crate::{
    E, Lower, Result, slot_content,
    ir::{Expr, Kind, Stmt, Type},
    patterns::local,
};
use rustc_middle::ty::{Instance, TypingEnv};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Adt {
    UnixPath,
    UnixOsStr,
    /// regex-automata's thread-safe cache pool. Its values are scratch
    /// space a search may reset at will, so in single-threaded BAML a pool
    /// is its constructor and each `get` builds a fresh value.
    Pool,
    /// The value a pool handed out; dropping or putting it back is a no-op.
    PoolGuard,
    /// `std::io::Error`, as the class `IO_ERROR` of its kind and message.
    IoError,
    /// `std::io::ErrorKind`, as the name of its variant.
    IoErrorKind,
    /// `std::num::ParseIntError`, as the class `PARSE_INT_ERROR` holding the
    /// name of its `IntErrorKind`.
    ParseIntError,
    /// `fmt::Formatter`, as a slot of the text written so far.
    Formatter,
    /// `fmt::Error`, as an empty class.
    FmtError,
    /// `OnceCell` and `OnceLock`. Initialization runs at each `get_or_init`,
    /// so the cell itself holds nothing; that agrees with Rust for the pure
    /// initializers lazily computed values have.
    Once,
    /// `LazyCell` and `LazyLock`, as their initializer; each dereference
    /// runs it, like `Once`.
    Lazy,
    /// `str::Lines`, as the array of lines BAML's `lines` returns.
    Lines,
    /// `anyhow::Error`, as the class `ANYHOW_ERROR` of its message and the
    /// messages of its causes, outermost first.
    AnyhowError,
    Cow,
    Option,
    Result,
    Vec,
    String,
    Chars,
    ExitCode,
    /// Unique heap ownership. Erased to its contents; cloning is not identity.
    Box,
    /// Shared immutable ownership. Erased to its contents; cloning shares.
    Shared,
    /// `Cell` and `RefCell`: a one-field class, so every holder observes
    /// writes, including to scalar contents and wholesale replacement.
    Cell,
    /// `Ref` and `RefMut` borrow guards: the cell itself, read through `.value`.
    Guard,
    /// `Peekable` over a sequence: a class holding the items and a cursor.
    Peekable,
    /// `HashMap`, whatever its hasher: a BAML map.
    Map,
    /// `NonZero<T>`: its integer, which construction checks.
    NonZero,
    /// `PoisonError<T>`: never constructed, since panics abort. Its data.
    PoisonError,
    /// A borrowing slice iterator: the sequence itself.
    SliceIter,
    /// `Rev` over a sequence: a reversed copy.
    Rev,
    /// `Iterator::take_while` over a sequence, as the array of its prefix.
    TakeWhile,
    /// Borrowing map iterators, collected to arrays.
    MapKeys,
    MapValues,
    MapEntries,
    /// An owning sequence iterator (`vec::IntoIter`, `array::IntoIter`,
    /// `option::IntoIter`): a class of the items and the next position.
    Cursor,
    /// `iter::Map`: a class of the inner iterator and the function.
    MapIter,
    /// `TryFromIntError` and `TryFromCharError`, as an empty class.
    TryFromError,
    /// `BTreeSet`: an array of its distinct elements, compared by value
    /// (byte `Cow`s by their bytes). Iteration, which would observe the
    /// sorted order, is unsupported.
    Set,
    /// The `union` and `intersection` of two sets, as an array that only
    /// `count` consumes.
    SetView,
    /// `slice::Windows`: the array of windows, which no closure observes.
    Windows,
    /// `std::time::Instant`, as `baml.time.Instant`.
    Instant,
    /// `std::time::Duration`, as `baml.time.Duration`.
    Duration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Constant {
    CharMax,
    Success,
    Failure,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    PathNew,
    OsStrNew,
    OsBytes,
    AsRef,
    StartsWith,
    StripPrefix,
    First,
    Last,
    IsSomeAnd,
    BorrowBytes,
    CopyBytes,
    CowIntoOwned,
    UnwrapErr,
    IsErr,
    IsOk,
    Escape,
    Unescape,
    Format,
    WriteFmt,
    MustUse,
    StringNew,
    ToString,
    Join,
    UnwrapOr,
    Reverse,
    StringPush,
    IsSeparator,
    AtomicStore,
    AtomicFetchAdd,
    AtomicFetchSub,
    AtomicCompareExchange,
    VecPop,
    VecClear,
    MutexLock,
    NonZeroNew,
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    MapNew,
    MapInsert,
    MapGet,
    MapContains,
    MapRemove,
    MapLen,
    MapIsEmpty,
    MapKeys,
    MapValues,
    MapEntries,
    MapEntry,
    EntryOrInsert,
    EntryOrInsertWith,
    EntryOrDefault,
    Peekable,
    PeekableNext,
    PeekablePeek,
    PeekableClone,
    OptionIsSome,
    OptionIsNone,
    OptionUnwrap,
    OptionExpect,
    OptionUnwrapOrDefault,
    Identity,
    Min,
    Max,
    From,
    Into,
    VecNew,
    VecLiteral,
    Push,
    Extend,
    SliceEmpty,
    SliceToVec,
    SortByKey,
    BinarySearchByKey,
    ResultOk,
    Unwrap,
    StringFromUtf8,
    Map,
    FromElem,
    WithCapacity,
    CloneValue,
    PoolNew,
    FirstMut,
    IoErrorNew,
    Print,
    EPrint,
    FormatterWriteStr,
    ResultMap,
    OnceNew,
    OnceGetOrInit,
    LazyNew,
    LazyForce,
    ResultUnwrapOr,
    ResultUnwrapOrElse,
    ResultMapErr,
    /// A `str` or `char` method with the same meaning as the named BAML
    /// string method, over string-valued arguments.
    TextMethod(&'static str),
    /// `checked_add`, `checked_sub` or `checked_mul` on an integer, by
    /// the BAML operator.
    Checked(&'static str),
    TakeWhile,
    StrSplitAt,
    OptionOkOr,
    OptionOkOrElse,
    AnyhowFormatErr,
    AnyhowMsg,
    AnyhowKindNew,
    AnyhowContext,
    AnyhowWithContext,
    FormatterWriteFmt,
    DisplayFmt,
    IoErrorOther,
    IoErrorKind,
    LastMut,
    PoolGet,
    PoolPut,
    Any,
    All,
    SliceReverse,
    Swap,
    Chars,
    StrEmpty,
    StrBytes,
    StrLen,
    Parse,
    FromUtf8,
    Expect,
    MapOr,
    SliceLen,
    SliceGet,
    SlicePtr,
    Count,
    Collect,
    /// `Iterator::map`, consumed whole by `collect`.
    IterMap,
    /// `Iterator::cloned` and `Iterator::copied`, consumed whole by `collect`.
    IterCloned,
    /// `IntoIterator::into_iter` of an owned sequence; see `Adt::Cursor`.
    IntoCursor,
    /// `vec::IntoIter::as_slice`: the items not yet yielded.
    CursorRest,
    /// `TryFrom::try_from`, between integers and from `char` to an integer.
    TryFrom,
    SetNew,
    SetInsert,
    SetContains,
    SetFromIter,
    SetUnion,
    SetIntersection,
    /// `slice::windows`; see `Adt::Windows`.
    Windows,
    /// `OsString::into_string` and `OsStr::to_str`: the text when the bytes
    /// are valid UTF-8.
    OsToText,
    /// `OsStr::to_string_lossy` and `Path::to_string_lossy`.
    OsLossy,
    Enumerate,
    Abs,
    CellNew,
    CellBorrow,
    CellGet,
    /// `RefCell::get_mut`: the contents when held by reference, otherwise
    /// the cell itself, which is the slot a `&mut` to its contents lowers to.
    CellGetMut,
    SliceContains,
    /// `iter_mut` over a slice; lowered only as the head of a `for` loop.
    SliceIterMut,
    IterMax,
    IterMin,
    IterSum,
    IterTake,
    /// `sort` and `sort_unstable`: identical results for totally ordered
    /// elements, whose equal elements are indistinguishable.
    SliceSort,
    /// `char::is_control`: the general category Cc, which is exactly
    /// U+0000..=U+001F and U+007F..=U+009F.
    StringClear,
    CellSet,
    CellReplace,
    Neon(Neon),
    Time(crate::time::TimeOp),
}

fn int(n: u128) -> Expr {
    Expr {
        ty: Type::Int,
        kind: Kind::Integer(n),
    }
}

fn signed_int(n: i128) -> Expr {
    Expr {
        ty: Type::Int,
        kind: crate::int_literal(n as i64),
    }
}

/// The lossy UTF-8 decoding of bytes, each invalid sequence becoming U+FFFD.
fn lossy_text(bytes: Expr) -> Expr {
    Expr {
        ty: Type::String,
        kind: Kind::Method(
            Box::new(Expr {
                ty: Type::Named("uint8array".into()),
                kind: Kind::StaticCall("uint8array", "from_array", vec![bytes]),
            }),
            "to_string",
            vec![],
        ),
    }
}

/// `set.insert(key)`: whether the key was absent, adding it if so.
fn set_insert(set: Expr, key: Expr, tag: u32) -> Kind {
    let (s, k, fresh) = (
        format!("__port_set_{tag}"),
        format!("__port_key_{tag}"),
        format!("__port_fresh_{tag}"),
    );
    let (set_ty, key_ty) = (set.ty.clone(), key.ty.clone());
    let absent = Expr {
        ty: Type::Bool,
        kind: Kind::Not(Box::new(Expr {
            ty: Type::Bool,
            kind: Kind::Method(
                Box::new(local(&s, set_ty.clone())),
                "includes",
                vec![local(&k, key_ty.clone())],
            ),
        })),
    };
    Kind::Block(
        vec![
            Stmt::Let(s.clone(), set),
            Stmt::Let(k.clone(), key),
            Stmt::Let(fresh.clone(), absent),
            Stmt::If(
                local(&fresh, Type::Bool),
                vec![Stmt::Push(local(&s, set_ty), local(&k, key_ty))],
            ),
        ],
        Box::new(local(&fresh, Type::Bool)),
    )
}

/// The `char` whose code point is the byte, as `char::from(u8)` builds it.
fn byte_char(byte: Expr) -> Expr {
    let point = Expr {
        ty: Type::IntVec,
        kind: Kind::Array(vec![byte]),
    };
    Expr {
        ty: Type::Char,
        kind: Kind::StaticCall("string", "from_code_points", vec![point]),
    }
}

impl<'tcx> Lower<'_, 'tcx> {
    /// The representation of a `Vec` of `element`.
    fn sequence_of(&self, element: rustc_middle::ty::Ty<'tcx>, span: Span) -> Result<Type> {
        Ok(if element.is_usize() {
            Type::IntVec
        } else if element == self.tcx.types.u8 {
            Type::Bytes
        } else {
            Type::Array(Box::new(self.ty(element, span)?))
        })
    }

    fn declare_class(&self, prefix: &str, fields: Vec<(String, Type)>) -> Type {
        let shape = fields
            .iter()
            .map(|(n, t)| format!("{n}:{}", t.baml()))
            .collect::<Vec<_>>()
            .join(",");
        let name = format!("{prefix}{}", crate::encode::digest(&shape));
        self.instances
            .borrow_mut()
            .declarations
            .entry(name.clone())
            .or_insert_with(|| crate::Declaration::Class(fields));
        Type::Named(name)
    }

    /// The class of an owning iterator over `element`s; see `Adt::Cursor`.
    pub(super) fn cursor_class(
        &self,
        element: rustc_middle::ty::Ty<'tcx>,
        span: Span,
    ) -> Result<Type> {
        let items = self.sequence_of(element, span)?;
        Ok(self.declare_class(
            "__port_cursor_",
            vec![("items".into(), items), ("index".into(), Type::Int)],
        ))
    }

    /// The class of `iter::Map<I, F>`; see `Adt::MapIter`.
    pub(super) fn map_iter_class(
        &self,
        inner: rustc_middle::ty::Ty<'tcx>,
        f: rustc_middle::ty::Ty<'tcx>,
        span: Span,
    ) -> Result<Type> {
        let inner = self.ty(inner, span)?;
        let f = self.function_type(f, span)?;
        Ok(self.declare_class("__port_map_iter_", vec![("inner".into(), inner), ("f".into(), f)]))
    }

    /// The BAML function type of a closure or function item.
    fn function_type(&self, f: rustc_middle::ty::Ty<'tcx>, span: Span) -> Result<Type> {
        let f = self.specialize(f, span)?;
        if !matches!(f.kind(), rustc_middle::ty::FnDef(..)) {
            return self.ty(f, span);
        }
        let signature = self.tcx.instantiate_bound_regions_with_erased(f.fn_sig(self.tcx));
        Ok(Type::Function(
            signature
                .inputs()
                .iter()
                .map(|t| self.ty(*t, span))
                .collect::<Result<_>>()?,
            Box::new(self.ty(signature.output(), span)?),
        ))
    }

    /// `inner.map(f)` kept as an iterator: the function is applied as items
    /// are consumed.
    fn map_iter(&self, inner: &hir::Expr<'_>, f: &hir::Expr<'_>, result: &Type) -> Result<Kind> {
        let Type::Named(class) = result else {
            return Err(self.error(f.span, "map iterator"));
        };
        let function = self.function_value(f)?;
        Ok(Kind::Construct(
            class.clone(),
            vec![("inner".into(), self.expr(inner)?), ("f".into(), function)],
        ))
    }

    /// A callable argument as a BAML function value. Function paths become
    /// lambdas applying them.
    fn function_value(&self, f: &hir::Expr<'_>) -> Result<Expr> {
        let E::Path(_) = f.kind else {
            return self.expr(f);
        };
        let ty = self.function_type(self.types.expr_ty(f), f.span)?;
        let Type::Function(inputs, output) = &ty else {
            return Err(self.error(f.span, "callback function"));
        };
        let [input] = inputs.as_slice() else {
            return Err(self.error(f.span, "callback arity"));
        };
        let name = format!("__port_arg_{}", f.hir_id.local_id.as_u32());
        let applied = self.apply_callable(f, local(&name, input.clone()), output)?;
        Ok(Expr {
            kind: Kind::Lambda(vec![name], vec![Stmt::Return(applied)]),
            ty,
        })
    }

    /// The items a cursor has not yielded yet.
    fn cursor_rest(&self, cursor: Expr, tag: u32) -> Result<Expr> {
        let Type::Named(class) = &cursor.ty else {
            return Err(format!("unsupported iterator `{}`", cursor.ty.baml()));
        };
        let items_ty = match self.instances.borrow().declarations.get(class) {
            Some(crate::Declaration::Class(fields)) if fields.len() == 2 => fields[0].1.clone(),
            _ => return Err(format!("unsupported iterator `{class}`")),
        };
        let name = format!("__port_cursor_{tag}");
        let cursor_ty = cursor.ty.clone();
        let field = |n: &str, ty: Type| Expr {
            ty,
            kind: Kind::Field(Box::new(local(&name, cursor_ty.clone())), n.into()),
        };
        Ok(Expr {
            ty: items_ty.clone(),
            kind: Kind::Block(
                vec![Stmt::Let(name.clone(), cursor)],
                Box::new(Expr {
                    ty: items_ty.clone(),
                    kind: Kind::Slice(
                        Box::new(field("items", items_ty)),
                        Some(Box::new(field("index", Type::Int))),
                        None,
                    ),
                }),
            ),
        })
    }

    /// All remaining items of an iterator value of type `t`, and whether
    /// they are a fresh array. Consuming leaves the iterator unusable, so
    /// its position need not advance.
    fn materialize(
        &self,
        value: Expr,
        t: rustc_middle::ty::Ty<'tcx>,
        tag: u32,
    ) -> Result<Option<(Expr, bool)>> {
        let t = t.peel_refs();
        let rustc_middle::ty::Adt(def, args) = t.kind() else {
            return Ok(None);
        };
        Ok(match self.builtins.types.get(&def.did()) {
            Some(Adt::Cursor) => Some((self.cursor_rest(value, tag)?, true)),
            Some(Adt::MapIter) => {
                let Type::Named(class) = &value.ty else {
                    return Ok(None);
                };
                let fields = match self.instances.borrow().declarations.get(class) {
                    Some(crate::Declaration::Class(fields)) => fields.clone(),
                    _ => return Ok(None),
                };
                let name = format!("__port_map_iter_{tag}");
                let field = |i: usize| Expr {
                    ty: fields[i].1.clone(),
                    kind: Kind::Field(
                        Box::new(local(&name, value.ty.clone())),
                        fields[i].0.clone(),
                    ),
                };
                let Some((items, _)) = self.materialize(field(0), args.type_at(0), tag + 1)? else {
                    return Ok(None);
                };
                let Type::Function(_, output) = &fields[1].1 else {
                    return Ok(None);
                };
                let mapped_ty = Type::Array(output.clone());
                let mapped = Expr {
                    ty: mapped_ty.clone(),
                    kind: Kind::Method(Box::new(items), "map", vec![field(1)]),
                };
                Some((
                    Expr {
                        ty: mapped_ty,
                        kind: Kind::Block(vec![Stmt::Let(name, value)], Box::new(mapped)),
                    },
                    true,
                ))
            }
            Some(Adt::Vec | Adt::SliceIter | Adt::Rev) => Some((value, false)),
            _ => None,
        })
    }

    /// `iter.collect::<Vec<_>>()` over a sequence, optionally through one
    /// `map`. Collecting consumes the whole iterator, so mapping eagerly runs
    /// the closure on the same items in the same order.
    fn collect_vec(&self, iter: &hir::Expr<'_>, call: &hir::Expr<'_>) -> Result<Option<Kind>> {
        let copy = |items: Expr| Kind::Slice(Box::new(items), None, None);
        if let E::MethodCall(_, source, [f], _) = iter.kind
            && self.builtin(iter) == Some(Builtin::IterMap)
        {
            return Ok(match self.owned_sequence(source)? {
                Some(items) => Some(Kind::Method(Box::new(items), "map", vec![self.function_value(f)?])),
                None => None,
            });
        }
        if let E::MethodCall(_, source, [], _) = iter.kind
            && self.builtin(iter) == Some(Builtin::IterCloned)
        {
            let Some(items) = self.owned_sequence(source)? else {
                return Ok(None);
            };
            let rustc_middle::ty::Adt(_, args) =
                self.specialize(self.types.expr_ty(call), call.span)?.kind()
            else {
                return Ok(None);
            };
            let element = args.type_at(0);
            let lowered = self.ty(element, call.span)?;
            if immutable_value(&lowered) || self.shallow_elements(source)? {
                return Ok(Some(copy(items)));
            }
            // Each element goes through its own `Clone` impl.
            let Some(clone) = self
                .tcx
                .lang_items()
                .clone_trait()
                .and_then(|t| associated(self.tcx, t, sym::clone))
            else {
                return Ok(None);
            };
            let Some(instance) = Instance::try_resolve(
                self.tcx,
                TypingEnv::fully_monomorphized(),
                clone,
                self.tcx.mk_args(&[element.into()]),
            )
            .ok()
            .flatten()
            .filter(|&instance| self.transpiled(instance)) else {
                return Ok(None);
            };
            let name = format!("__port_clone_{}", iter.hir_id.local_id.as_u32());
            let cloned = Expr {
                ty: lowered.clone(),
                kind: self.call(instance, vec![local(&name, lowered.clone())])?,
            };
            let f = Expr {
                ty: Type::Function(vec![lowered.clone()], Box::new(lowered)),
                kind: Kind::Lambda(vec![name], vec![Stmt::Return(cloned)]),
            };
            return Ok(Some(Kind::Method(Box::new(items), "map", vec![f])));
        }
        if let Some(items) = self.owned_sequence(iter)? {
            return Ok(Some(copy(items)));
        }
        let tag = iter.hir_id.local_id.as_u32() * 8;
        let source = self.specialize(self.types.expr_ty(iter), iter.span)?;
        Ok(match self.materialize(self.expr(iter)?, source, tag)? {
            Some((items, true)) => Some(items.kind),
            Some((items, false)) => Some(copy(items)),
            None => None,
        })
    }

    /// The representation of a set of `element`s; see `Adt::Set`.
    pub(super) fn set_type(&self, element: rustc_middle::ty::Ty<'tcx>, span: Span) -> Result<Type> {
        Ok(Type::Array(Box::new(if self.is_byte_cow(element) {
            Type::Bytes
        } else {
            self.ty(element, span)?
        })))
    }

    /// `BTreeSet::from_iter(items)` over a sequence: its distinct elements.
    fn set_from_iter(&self, source: &hir::Expr<'_>, call: &hir::Expr<'_>) -> Result<Kind> {
        let span = call.span;
        let tag = call.hir_id.local_id.as_u32();
        let unsupported = || self.error(span, "set source");
        let source_ty = self.specialize(self.types.expr_ty(source), span)?;
        let items = match self.materialize(self.expr(source)?, source_ty, tag * 8)? {
            Some((items, _)) => items,
            None => return Err(unsupported()),
        };
        let element = match source_ty.peel_refs().kind() {
            rustc_middle::ty::Adt(_, args) => args.type_at(0),
            rustc_middle::ty::Array(t, _) | rustc_middle::ty::Slice(t) => *t,
            _ => return Err(unsupported()),
        };
        let set_ty = self.set_type(element, span)?;
        let Type::Array(key_ty) = set_ty.clone() else {
            return Err(unsupported());
        };
        let (out, item) = (format!("__port_set_{tag}"), format!("__port_item_{tag}"));
        let item_ty = match &items.ty {
            Type::Array(t) => (**t).clone(),
            _ => return Err(unsupported()),
        };
        let key = if self.is_byte_cow(element) {
            Expr {
                ty: Type::Bytes,
                kind: Kind::Match(
                    Box::new(local(&item, item_ty.clone())),
                    self.cow_byte_arms(element, span)?,
                ),
            }
        } else {
            local(&item, item_ty)
        };
        let insert = Expr {
            ty: Type::Bool,
            kind: set_insert(local(&out, set_ty.clone()), key, tag),
        };
        Ok(Kind::Block(
            vec![
                Stmt::Let(
                    out.clone(),
                    Expr {
                        ty: set_ty.clone(),
                        kind: Kind::Array(Vec::new()),
                    },
                ),
                Stmt::For {
                    index: None,
                    item,
                    items,
                    body: vec![Stmt::Eval(insert)],
                },
            ],
            Box::new(local(&out, (Type::Array(key_ty)).clone())),
        ))
    }

    /// The bytes as text when they are valid UTF-8: `Ok(text)` or
    /// `Err(bytes)` for a `Result`, otherwise the text or null. Bytes are
    /// valid exactly when their lossy decoding encodes back to them.
    fn os_to_text(&self, bytes: &hir::Expr<'_>, call: &hir::Expr<'_>, result: &Type) -> Result<Kind> {
        let span = call.span;
        let tag = call.hir_id.local_id.as_u32();
        let (b, text) = (format!("__port_bytes_{tag}"), format!("__port_text_{tag}"));
        let value = self.expr(bytes)?;
        if value.ty != Type::Bytes {
            return Err(self.error(span, "non-byte OS string"));
        }
        let held = || local(&b, Type::Bytes);
        let decoded = lossy_text(held());
        let valid = Expr {
            ty: Type::Bool,
            kind: Kind::Binary(
                "==",
                Box::new(Expr {
                    ty: Type::Bytes,
                    kind: Kind::Utf8Bytes(Box::new(local(&text, Type::String))),
                }),
                Box::new(held()),
            ),
        };
        let (ok, err) = if let Type::Optional(_) = result {
            (
                local(&text, Type::String),
                Expr { ty: result.clone(), kind: Kind::Null },
            )
        } else {
            let target = self.specialize(self.types.expr_ty(call), span)?;
            let construct = |item, value| -> Result<Expr> {
                Ok(Expr {
                    ty: result.clone(),
                    kind: Kind::Construct(
                        self.result_variant(target, item, span)?,
                        vec![("item0".into(), value)],
                    ),
                })
            };
            (
                construct(LangItem::ResultOk, local(&text, Type::String))?,
                construct(LangItem::ResultErr, held())?,
            )
        };
        Ok(Kind::Block(
            vec![Stmt::Let(b.clone(), value), Stmt::Let(text.clone(), decoded)],
            Box::new(Expr {
                ty: result.clone(),
                kind: Kind::Select(Box::new(valid), Box::new(ok), Box::new(err)),
            }),
        ))
    }

    /// `data.windows(size)`: each run of `size` consecutive elements.
    fn windows(&self, data: &hir::Expr<'_>, size: &hir::Expr<'_>, call: &hir::Expr<'_>) -> Result<Kind> {
        let tag = call.hir_id.local_id.as_u32();
        let data = self.byte_value(data)?;
        let data_ty = data.ty.clone();
        let window_ty = if data_ty == Type::Bytes16 { Type::Bytes } else { data_ty.clone() };
        let out_ty = Type::Array(Box::new(window_ty.clone()));
        let (d, n, i, out) = (
            format!("__port_data_{tag}"),
            format!("__port_size_{tag}"),
            format!("__port_index_{tag}"),
            format!("__port_windows_{tag}"),
        );
        let var = |name: &str, ty: Type| local(name, ty);
        let add = |a: Expr, b: Expr| Expr {
            ty: Type::Int,
            kind: Kind::Binary("+", Box::new(a), Box::new(b)),
        };
        let size_zero = Expr {
            ty: Type::Bool,
            kind: Kind::Binary("==", Box::new(var(&n, Type::Int)), Box::new(int(0))),
        };
        let panic = Stmt::Eval(Expr {
            ty: Type::Unit,
            kind: Kind::Panic("window size must be non-zero".into()),
        });
        let fits = Expr {
            ty: Type::Bool,
            kind: Kind::Binary(
                "<=",
                Box::new(add(var(&i, Type::Int), var(&n, Type::Int))),
                Box::new(Expr {
                    ty: Type::Int,
                    kind: Kind::Length(Box::new(var(&d, data_ty.clone()))),
                }),
            ),
        };
        let window = Expr {
            ty: window_ty,
            kind: Kind::Method(
                Box::new(var(&d, data_ty.clone())),
                "slice",
                vec![var(&i, Type::Int), add(var(&i, Type::Int), var(&n, Type::Int))],
            ),
        };
        Ok(Kind::Block(
            vec![
                Stmt::Let(d.clone(), data),
                Stmt::Let(n.clone(), self.expr(size)?),
                Stmt::If(size_zero, vec![panic]),
                Stmt::Let(out.clone(), Expr { ty: out_ty.clone(), kind: Kind::Array(Vec::new()) }),
                Stmt::Let(i.clone(), int(0)),
                Stmt::While(
                    fits,
                    vec![
                        Stmt::Push(var(&out, out_ty.clone()), window),
                        Stmt::Update(i.clone(), "+=", int(1)),
                    ],
                ),
            ],
            Box::new(var(&out, out_ty)),
        ))
    }

    /// The empty class `TryFromIntError` and `TryFromCharError` lower to.
    pub(super) fn try_from_error(&self) -> Type {
        self.declare_class("__port_try_from_error_", Vec::new())
    }

    /// `T::try_from(value)` for integer `T` and an integer or `char` value:
    /// `Ok` when the value is in `T`'s range.
    fn try_from(&self, input: &hir::Expr<'_>, call: &hir::Expr<'_>) -> Result<Option<Kind>> {
        use rustc_middle::ty;
        let span = call.span;
        let source = self.specialize(self.types.expr_ty(input), span)?;
        let target = self.specialize(self.types.expr_ty(call), span)?;
        let ty::Adt(_, args) = target.kind() else {
            return Ok(None);
        };
        let Some((bits, signed)) = crate::int_layout(args.type_at(0)) else {
            return Ok(None);
        };
        let value = self.expr(input)?;
        // BAML ints are 64-bit; 64-bit unsigned values share the signed bits.
        let (value, from) = if source.is_char() {
            let points = Expr {
                ty: Type::IntVec,
                kind: Kind::Method(Box::new(value), "to_code_points", vec![]),
            };
            let point = Expr {
                ty: Type::Int,
                kind: Kind::Index(Box::new(points), Box::new(int(0))),
            };
            (point, (32, false))
        } else if let Some(layout) = crate::int_layout(source) {
            (value, layout)
        } else {
            return Ok(None);
        };
        let tag = call.hir_id.local_id.as_u32();
        let name = format!("__port_try_{tag}");
        let held = || local(&name, Type::Int);
        let compare = |op, bound: i128| Expr {
            ty: Type::Bool,
            kind: Kind::Binary(op, Box::new(held()), Box::new(signed_int(bound))),
        };
        let range = |(bits, signed): (u64, bool)| {
            if signed {
                (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
            } else {
                (0, (1i128 << bits) - 1)
            }
        };
        let (low, high) = range((bits, signed));
        let mut checks = Vec::new();
        if from == (64, false) {
            // Values from 2^63 up are negative in their BAML representation.
            if (bits, signed) != (64, false) {
                checks.push(compare(">=", 0));
            }
            if bits < 64 {
                checks.push(compare("<=", high));
            }
        } else {
            let (source_low, source_high) = range(from);
            if source_low < low {
                checks.push(compare(">=", low));
            }
            if source_high > high {
                checks.push(compare("<=", high));
            }
        }
        let ok = self.result_variant(target, LangItem::ResultOk, span)?;
        let err = self.result_variant(target, LangItem::ResultErr, span)?;
        let result = self.ty(target, span)?;
        let success = Expr {
            ty: result.clone(),
            kind: Kind::Construct(ok, vec![("item0".into(), held())]),
        };
        let failure = Expr {
            ty: result.clone(),
            kind: Kind::Construct(
                err,
                vec![(
                    "item0".into(),
                    Expr {
                        ty: self.try_from_error(),
                        kind: Kind::Construct(
                            match self.try_from_error() {
                                Type::Named(n) => n,
                                _ => unreachable!("declared as a class"),
                            },
                            Vec::new(),
                        ),
                    },
                )],
            ),
        };
        let tail = match checks.into_iter().reduce(|a, b| Expr {
            ty: Type::Bool,
            kind: Kind::Binary("&&", Box::new(a), Box::new(b)),
        }) {
            Some(fits) => Expr {
                ty: result.clone(),
                kind: Kind::Select(Box::new(fits), Box::new(success), Box::new(failure)),
            },
            None => success,
        };
        Ok(Some(Kind::Block(vec![Stmt::Let(name, value)], Box::new(tail))))
    }

    fn result_variant(
        &self,
        result: rustc_middle::ty::Ty<'tcx>,
        item: LangItem,
        span: Span,
    ) -> Result<String> {
        let id = self
            .tcx
            .lang_items()
            .get(item)
            .ok_or_else(|| self.error(span, "missing Result variant"))?;
        self.class(result, hir::def::Res::Def(DefKind::Variant, id), span)
    }

    /// A standard `From` conversion of `value` from `t` to `dest`.
    fn convert(
        &self,
        value: Expr,
        t: rustc_middle::ty::Ty<'tcx>,
        dest: rustc_middle::ty::Ty<'tcx>,
        result: &Type,
    ) -> Option<Kind> {
        // The reflexive impl, and `String` from `&str`, which BAML copies
        // on assignment.
        if t == dest || (t.peel_refs().is_str() && *result == Type::String) {
            Some(value.kind)
        } else if t.peel_refs().is_str() && *result == Type::Bytes {
            Some(Kind::Utf8Bytes(Box::new(value)))
        } else if t.is_bool() && *result == Type::Int {
            Some(Kind::BoolToInt(Box::new(value)))
        } else if t == self.tcx.types.u8 && *result == Type::ExitCode {
            Some(value.kind)
        } else if let (Some(from), Some(to)) = (crate::int_layout(t), crate::int_layout(dest)) {
            // Integer `From` impls exist only for lossless widenings.
            Some(crate::int_cast(value, from, to))
        } else if t == self.tcx.types.u8 && *result == Type::Char {
            Some(byte_char(value).kind)
        } else if crate::int_layout(t).is_some() && *result == Type::Float {
            Some(Kind::ToFloat(Box::new(value)))
        } else if self.unix_bytes(t.peel_refs()) && self.unix_bytes(dest) {
            // An owned source moves; a borrowed one is copied.
            Some(if t.is_ref() {
                Kind::Slice(Box::new(value), None, None)
            } else {
                value.kind
            })
        } else {
            None
        }
    }

    /// Whether `t` is a Unix path or OS string, which lower to their bytes.
    fn unix_bytes(&self, t: rustc_middle::ty::Ty<'tcx>) -> bool {
        matches!(t.kind(), rustc_middle::ty::Adt(def, _)
            if matches!(self.builtins.types.get(&def.did()), Some(Adt::UnixPath | Adt::UnixOsStr)))
    }

    /// `From::from` or `Into::into` applied as a callback, by its signature.
    pub(super) fn convert_callback(&self, instance: Instance<'tcx>, arg: Expr, result: &Type) -> Option<Kind> {
        let signature = self.tcx.instantiate_bound_regions_with_erased(
            self.tcx.fn_sig(instance.def_id()).instantiate(self.tcx, instance.args).skip_normalization(),
        );
        let [input] = signature.inputs() else {
            return None;
        };
        self.convert(arg, *input, signature.output(), result)
    }

    /// The transpiled `FromStr::from_str` a `str::parse` call delegates to.
    fn from_str(&self, call: &hir::Expr<'_>) -> Result<Option<Instance<'tcx>>> {
        let Some(from_str) = self.tcx.get_diagnostic_item(Symbol::intern("from_str_method")) else {
            return Ok(None);
        };
        let target = self
            .specialize(self.types.node_args(call.hir_id), call.span)?
            .type_at(0);
        Ok(Instance::try_resolve(
            self.tcx,
            TypingEnv::fully_monomorphized(),
            from_str,
            self.tcx.mk_args(&[target.into()]),
        )
        .ok()
        .flatten()
        .filter(|&instance| self.transpiled(instance)))
    }

    /// The items of a sequence iterator, including `IntoIterator::into_iter`
    /// of a sequence, which yields the same items.
    pub(crate) fn owned_sequence(&self, iter: &hir::Expr<'_>) -> Result<Option<Expr>> {
        if self.sequence_head(iter)? {
            return Ok(Some(self.expr(iter)?));
        }
        if let E::MethodCall(_, receiver, [], _) = iter.kind
            && self
                .types
                .type_dependent_def_id(iter.hir_id)
                .is_some_and(|id| self.tcx.is_lang_item(id, LangItem::IntoIterIntoIter))
            && self.sequence_head(receiver)?
        {
            return Ok(Some(self.expr(receiver)?));
        }
        Ok(None)
    }

    fn shallow_elements(&self, sequence: &hir::Expr<'_>) -> Result<bool> {
        let t = self
            .specialize(self.types.expr_ty_adjusted(sequence), sequence.span)?
            .peel_refs();
        let elem = match t.kind() {
            rustc_middle::ty::Slice(e) | rustc_middle::ty::Array(e, _) => *e,
            rustc_middle::ty::Adt(def, args)
                if self.builtins.types.get(&def.did()) == Some(&Adt::Vec) =>
            {
                args.type_at(0)
            }
            _ => return Ok(false),
        };
        Ok(self
            .tcx
            .type_is_copy_modulo_regions(TypingEnv::fully_monomorphized(), elem)
            || elem.peel_refs().is_str()
            || matches!(elem.kind(), rustc_middle::ty::Adt(def, _)
                if self.builtins.types.get(&def.did()) == Some(&Adt::String)))
    }

    // `insert`, `get` and `remove` return the previous value as an option.
    // When the value type is itself nullable, presence comes from `has`.
    fn map_access(
        &self,
        map: &hir::Expr<'_>,
        op: Builtin,
        rest: &[&hir::Expr<'_>],
        result: &Type,
    ) -> Result<Kind> {
        let method = match op {
            Builtin::MapInsert => "set",
            Builtin::MapGet => "get",
            _ => "delete",
        };
        let target = self.expr(map)?;
        let args = rest
            .iter()
            .map(|x| self.expr(x))
            .collect::<Result<Vec<_>>>()?;
        let Some((class, payload)) = self.some_payload(result) else {
            return Ok(Kind::Method(Box::new(target), method, args));
        };
        let id = map.hir_id.local_id.as_u32();
        let (name, key) = (format!("__port_map_{id}"), format!("__port_key_{id}"));
        let map_ty = target.ty.clone();
        let map_local = || local(&name, map_ty.clone());
        let mut args = args.into_iter();
        let key_value = args.next().ok_or_else(|| self.error(map.span, "map key"))?;
        let key_ty = key_value.ty.clone();
        let key_local = || local(&key, key_ty.clone());
        let mut setup = vec![
            Stmt::Let(name.clone(), target),
            Stmt::Let(key.clone(), key_value),
        ];
        let mut call_args = vec![key_local()];
        for (i, value) in args.enumerate() {
            let n = format!("__port_arg_{id}_{i}");
            call_args.push(local(&n, value.ty.clone()));
            setup.push(Stmt::Let(n, value));
        }
        let had = format!("__port_had_{id}");
        setup.push(Stmt::Let(
            had.clone(),
            Expr {
                ty: Type::Bool,
                kind: Kind::Method(Box::new(map_local()), "has", vec![key_local()]),
            },
        ));
        let old = format!("__port_old_{id}");
        let fields = if payload == Type::Unit {
            vec![]
        } else {
            setup.push(Stmt::Let(
                old.clone(),
                Expr {
                    ty: payload.clone(),
                    kind: Kind::Method(Box::new(map_local()), "get", vec![key_local()]),
                },
            ));
            vec![("value".into(), local(&old, payload))]
        };
        if op != Builtin::MapGet {
            setup.push(Stmt::Eval(Expr {
                ty: Type::Unit,
                kind: Kind::Method(Box::new(map_local()), method, call_args),
            }));
        }
        let previous = Expr {
            ty: result.clone(),
            kind: Kind::Select(
                Box::new(local(&had, Type::Bool)),
                Box::new(Expr {
                    ty: Type::Named(class.clone()),
                    kind: Kind::Construct(class, fields),
                }),
                Box::new(Expr {
                    ty: result.clone(),
                    kind: Kind::Null,
                }),
            ),
        };
        Ok(Kind::Block(setup, Box::new(previous)))
    }

    // `map.entry(key).or_insert(value)` and its lazy and default variants.
    fn entry_or(
        &self,
        entry: &hir::Expr<'_>,
        op: Builtin,
        value: Option<&hir::Expr<'_>>,
        result: &Type,
    ) -> Result<Kind> {
        let E::MethodCall(_, map, [key], _) = entry.kind else {
            return Err(self.error(entry.span, "map entry"));
        };
        if self.builtin(entry) != Some(Builtin::MapEntry) {
            return Err(self.error(entry.span, "map entry"));
        }
        let target = self.expr(map)?;
        let key = self.expr(key)?;
        match op {
            Builtin::EntryOrInsert | Builtin::EntryOrDefault => {
                // Rust evaluates the inserted value even when the key exists.
                let value = match value {
                    Some(value) if op == Builtin::EntryOrInsert => self.expr(value)?,
                    _ => Expr {
                        ty: result.clone(),
                        kind: crate::zero_value(result)
                            .ok_or_else(|| self.error(entry.span, "default map value"))?,
                    },
                };
                Ok(Kind::Method(
                    Box::new(target),
                    "get_or_insert",
                    vec![key, value],
                ))
            }
            _ => {
                let make = value.ok_or_else(|| self.error(entry.span, "or_insert_with"))?;
                let id = entry.hir_id.local_id.as_u32();
                let (name, k) = (format!("__port_map_{id}"), format!("__port_key_{id}"));
                let map_ty = target.ty.clone();
                let map_local = || local(&name, map_ty.clone());
                let key_ty = key.ty.clone();
                let key_local = || local(&k, key_ty.clone());
                let slot = || Expr {
                    ty: result.clone(),
                    kind: Kind::Index(Box::new(map_local()), Box::new(key_local())),
                };
                let missing = Expr {
                    ty: Type::Bool,
                    kind: Kind::Not(Box::new(Expr {
                        ty: Type::Bool,
                        kind: Kind::Method(Box::new(map_local()), "has", vec![key_local()]),
                    })),
                };
                let made = Expr {
                    ty: result.clone(),
                    kind: Kind::Invoke(Box::new(self.expr(make)?), vec![]),
                };
                Ok(Kind::Block(
                    vec![
                        Stmt::Let(name.clone(), target),
                        Stmt::Let(k.clone(), key),
                        Stmt::If(missing, vec![Stmt::Assign(slot(), made)]),
                    ],
                    Box::new(slot()),
                ))
            }
        }
    }

    // Read-modify-write on an atomic, which yields the value it replaced.
    fn atomic_update(
        &self,
        cell: &hir::Expr<'_>,
        op: Builtin,
        rest: &[&hir::Expr<'_>],
        result: &Type,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let span = call.span;
        let target = self.expr(cell)?;
        let tag = call.hir_id.local_id.as_u32();
        let (held, old) = (format!("__port_cell_{tag}"), format!("__port_old_{tag}"));
        let cell_ty = target.ty.clone();
        let value_ty = match self.instances.borrow().declarations.get(match &cell_ty {
            Type::Named(n) => n,
            _ => return Err(self.error(span, "atomic receiver")),
        }) {
            Some(crate::Declaration::Class(fields)) => fields[0].1.clone(),
            _ => return Err(self.error(span, "atomic receiver")),
        };
        let value = || Expr {
            ty: value_ty.clone(),
            kind: Kind::Field(Box::new(local(&held, cell_ty.clone())), "value".into()),
        };
        let mut setup = vec![
            Stmt::Let(held.clone(), target),
            Stmt::Let(old.clone(), value()),
        ];
        let arg = |i: usize| -> Result<Expr> {
            self.expr(
                rest.get(i)
                    .ok_or_else(|| self.error(span, "atomic operand"))?,
            )
        };
        if op != Builtin::AtomicCompareExchange {
            let operator = if op == Builtin::AtomicFetchAdd {
                "+"
            } else {
                "-"
            };
            let layout = rest
                .first()
                .and_then(|x| crate::int_layout(self.types.expr_ty(x)))
                .ok_or_else(|| self.error(span, "atomic integer"))?;
            let next = Expr {
                ty: value_ty.clone(),
                kind: Kind::Binary(
                    operator,
                    Box::new(local(&old, value_ty.clone())),
                    Box::new(arg(0)?),
                ),
            };
            setup.push(Stmt::Assign(
                value(),
                Expr {
                    ty: value_ty.clone(),
                    kind: crate::int_cast(next, (64, true), layout),
                },
            ));
            return Ok(Kind::Block(setup, Box::new(local(&old, value_ty))));
        }
        let (current, new) = (format!("__port_current_{tag}"), format!("__port_new_{tag}"));
        setup.push(Stmt::Let(current.clone(), arg(0)?));
        setup.push(Stmt::Let(new.clone(), arg(1)?));
        let variant = |item| -> Result<String> {
            let id = self
                .tcx
                .lang_items()
                .get(item)
                .ok_or_else(|| self.error(span, "missing Result variant"))?;
            self.class(
                self.types.expr_ty(call),
                hir::def::Res::Def(DefKind::Variant, id),
                span,
            )
        };
        let wrap = |class| Expr {
            ty: result.clone(),
            kind: Kind::Construct(class, vec![("item0".into(), local(&old, value_ty.clone()))]),
        };
        let matched = Expr {
            ty: Type::Bool,
            kind: Kind::Binary(
                "==",
                Box::new(local(&old, value_ty.clone())),
                Box::new(local(&current, value_ty.clone())),
            ),
        };
        let swapped = Expr {
            ty: result.clone(),
            kind: Kind::Block(
                vec![Stmt::Assign(value(), local(&new, value_ty.clone()))],
                Box::new(wrap(variant(LangItem::ResultOk)?)),
            ),
        };
        Ok(Kind::Block(
            setup,
            Box::new(Expr {
                ty: result.clone(),
                kind: Kind::Select(
                    Box::new(matched),
                    Box::new(swapped),
                    Box::new(wrap(variant(LangItem::ResultErr)?)),
                ),
            }),
        ))
    }

    fn peekable_method(&self, input: &hir::Expr<'_>, op: Builtin, result: &Type) -> Result<Kind> {
        let value = self.expr(input)?;
        let Type::Named(class) = value.ty.clone() else {
            return Err(self.error(input.span, "peekable receiver"));
        };
        let items_ty = match self.instances.borrow().declarations.get(&class) {
            Some(crate::Declaration::Class(fields)) if fields.len() == 2 => fields[0].1.clone(),
            _ => return Err(self.error(input.span, "peekable receiver")),
        };
        let name = format!("__port_cursor_{}", input.hir_id.local_id.as_u32());
        let field = |field: &str, ty| Expr {
            ty,
            kind: Kind::Field(Box::new(local(&name, value.ty.clone())), field.into()),
        };
        let items = || field("items", items_ty.clone());
        let index = || field("index", Type::Int);
        let tail = if op == Builtin::PeekableClone {
            // The items never change, so only the position is copied.
            Expr {
                ty: value.ty.clone(),
                kind: Kind::Construct(
                    class,
                    vec![("items".into(), items()), ("index".into(), index())],
                ),
            }
        } else {
            let Type::Optional(element) = result else {
                return Err(self.error(input.span, "peekable element"));
            };
            let current = Expr {
                ty: (**element).clone(),
                kind: Kind::Index(Box::new(items()), Box::new(index())),
            };
            let present = if op == Builtin::PeekableNext {
                let item = format!("__port_item_{}", input.hir_id.local_id.as_u32());
                let advance = Expr {
                    ty: Type::Int,
                    kind: Kind::Binary(
                        "+",
                        Box::new(index()),
                        Box::new(Expr {
                            ty: Type::Int,
                            kind: Kind::Integer(1),
                        }),
                    ),
                };
                Expr {
                    ty: current.ty.clone(),
                    kind: Kind::Block(
                        vec![
                            Stmt::Let(item.clone(), current),
                            Stmt::Assign(index(), advance),
                        ],
                        Box::new(local(&item, (**element).clone())),
                    ),
                }
            } else {
                current
            };
            let in_bounds = Expr {
                ty: Type::Bool,
                kind: Kind::Binary(
                    "<",
                    Box::new(index()),
                    Box::new(Expr {
                        ty: Type::Int,
                        kind: Kind::Length(Box::new(items())),
                    }),
                ),
            };
            let absent = Expr {
                ty: result.clone(),
                kind: Kind::Null,
            };
            Expr {
                ty: result.clone(),
                kind: Kind::Select(Box::new(in_bounds), Box::new(present), Box::new(absent)),
            }
        };
        Ok(Kind::Block(vec![Stmt::Let(name, value)], Box::new(tail)))
    }

    /// `input.context(c)` / `input.with_context(f)` on a `Result` or an
    /// `Option`: an error or `None` becomes an `anyhow::Error` whose message
    /// is the context and whose causes are the original error's messages.
    fn anyhow_context(
        &self,
        input: &hir::Expr<'_>,
        context: &hir::Expr<'_>,
        lazy: bool,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        use rustc_middle::ty;
        let span = call.span;
        let tag = call.hir_id.local_id.as_u32();
        let source = self.specialize(self.types.expr_ty(input), span)?;
        let target = self.types.expr_ty(call);
        let result = self.ty(target, span)?;
        // Lowering a type declares the classes of its variants.
        self.ty(source, span)?;
        let ty::Adt(def, args) = source.kind() else {
            return Err(self.error(span, "context receiver"));
        };
        let variant = |item| {
            let id = self
                .tcx
                .lang_items()
                .get(item)
                .ok_or_else(|| self.error(span, "missing lang item"))?;
            Ok::<_, String>(hir::def::Res::Def(DefKind::Variant, id))
        };
        // `C` is the context's type: the method's first own generic argument.
        let node_args = self.specialize(self.types.node_args(call.hir_id), span)?;
        let context_ty = node_args.type_at(node_args.len() - if lazy { 2 } else { 1 });
        let message = if lazy {
            let f = self.expr(context)?;
            let produced = Expr {
                ty: self.ty(context_ty, span)?,
                kind: Kind::Invoke(Box::new(f), Vec::new()),
            };
            self.display_value(produced, context_ty, span, tag)?
        } else {
            self.display_string(context)?
        };
        let value = format!("__port_ctx_value_{tag}");
        let payload = args.type_at(0);
        let ok_fields = if payload.is_unit() {
            Vec::new()
        } else {
            vec![("item0".into(), local(&value, self.ty(payload, span)?))]
        };
        let ok = Expr {
            ty: result.clone(),
            kind: Kind::Construct(self.class(target, variant(LangItem::ResultOk)?, span)?, ok_fields),
        };
        let err_class = self.class(target, variant(LangItem::ResultErr)?, span)?;
        let err = |causes| Expr {
            ty: result.clone(),
            kind: Kind::Construct(
                err_class,
                vec![(
                    "item0".into(),
                    Expr {
                        ty: Type::Named(ANYHOW_ERROR.into()),
                        kind: anyhow_error(message, causes),
                    },
                )],
            ),
        };
        let bind = |name: &str, t: ty::Ty<'tcx>| {
            if t.is_unit() {
                Vec::new()
            } else {
                vec![("item0".into(), crate::Pattern::Binding(name.into(), None))]
            }
        };
        let arm = |pattern, body| crate::MatchArm {
            pattern,
            guard: None,
            body: crate::ArmBody::Value(body),
        };
        let input_value = self.expr(input)?;
        let arms = match self.builtins.types.get(&def.did()) {
            Some(Adt::Result) => {
                let error = format!("__port_ctx_error_{tag}");
                let error_ty = args.type_at(1);
                let lowered = local(&error, self.ty(error_ty, span)?);
                let causes = if self.is_anyhow(error_ty) {
                    // The wrapped error's own message leads its causes.
                    vec![Expr {
                        ty: Type::Array(Box::new(Type::String)),
                        kind: Kind::Method(
                            Box::new(Expr {
                                ty: Type::Array(Box::new(Type::String)),
                                kind: Kind::Array(vec![Expr {
                                    ty: Type::String,
                                    kind: Kind::Field(Box::new(local(&error, lowered.ty.clone())), "message".into()),
                                }]),
                            }),
                            "concat",
                            vec![Expr {
                                ty: Type::Array(Box::new(Type::String)),
                                kind: Kind::Field(Box::new(lowered), "causes".into()),
                            }],
                        ),
                    }]
                } else {
                    vec![self.display_value(lowered, error_ty, span, tag)?]
                };
                vec![
                    arm(
                        crate::Pattern::Class(
                            self.class(source, variant(LangItem::ResultOk)?, span)?,
                            bind(&value, payload),
                        ),
                        ok,
                    ),
                    arm(
                        crate::Pattern::Class(
                            self.class(source, variant(LangItem::ResultErr)?, span)?,
                            bind(&error, error_ty),
                        ),
                        err(causes),
                    ),
                ]
            }
            _ => return Err(self.error(span, "context receiver")),
        };
        Ok(Kind::Match(Box::new(input_value), arms))
    }

    /// A builtin applied to already lowered arguments, for the builtins
    /// that need nothing but their values (callbacks passed by path).
    pub(super) fn builtin_values(&self, id: DefId, mut args: Vec<Expr>) -> Option<Kind> {
        let op = self.builtins.calls.get(&id).copied()?;
        match (op, args.as_slice()) {
            (Builtin::Identity, [_]) => Some(args.remove(0).kind),
            (Builtin::IsSeparator, [c]) if matches!(c.ty, Type::Char | Type::String) => {
                Some(Kind::Binary(
                    "==",
                    Box::new(args.remove(0)),
                    Box::new(Expr {
                        ty: Type::String,
                        kind: Kind::String("/".into()),
                    }),
                ))
            }
            (Builtin::TextMethod(method), [receiver, rest @ ..])
                if matches!(receiver.ty, Type::String | Type::Char)
                    && rest
                        .iter()
                        .all(|v| matches!(v.ty, Type::String | Type::Char | Type::Int)) =>
            {
                let receiver = args.remove(0);
                Some(Kind::Method(Box::new(receiver), method, args))
            }
            _ => None,
        }
    }

    /// `input.unwrap_or(default)`, which evaluates `default` first, or
    /// `input.unwrap_or_else(f)`, which calls `f` with the error.
    fn result_unwrap_or(
        &self,
        input: &hir::Expr<'_>,
        fallback: &hir::Expr<'_>,
        lazy: bool,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        use rustc_middle::ty;
        let span = call.span;
        let tag = call.hir_id.local_id.as_u32();
        let source = self.specialize(self.types.expr_ty(input), span)?;
        // Lowering a type declares the classes of its variants.
        self.ty(source, span)?;
        let ty::Adt(_, args) = source.kind() else {
            return Err(self.error(span, "Result unwrap_or"));
        };
        let variant = |item| {
            let id = self
                .tcx
                .lang_items()
                .get(item)
                .ok_or_else(|| self.error(span, "missing lang item"))?;
            Ok::<_, String>(hir::def::Res::Def(DefKind::Variant, id))
        };
        if args.type_at(0).is_unit() {
            return Err(self.error(span, "unit Result unwrap_or"));
        }
        let value_ty = self.ty(args.type_at(0), span)?;
        let (ok, err, default) = (
            format!("__port_ok_{tag}"),
            format!("__port_err_{tag}"),
            format!("__port_default_{tag}"),
        );
        let mut setup = Vec::new();
        let (err_bind, otherwise) = if lazy {
            let error_ty = args.type_at(1);
            let (bind, arg) = if error_ty.is_unit() {
                (Vec::new(), Expr { ty: Type::Unit, kind: Kind::Null })
            } else {
                (
                    vec![("item0".into(), crate::Pattern::Binding(err.clone(), None))],
                    local(&err, self.ty(error_ty, span)?),
                )
            };
            (bind, self.apply_callable(fallback, arg, &value_ty)?)
        } else {
            setup.push(Stmt::Let(default.clone(), self.expr(fallback)?));
            (Vec::new(), local(&default, value_ty.clone()))
        };
        let matched = Expr {
            ty: value_ty.clone(),
            kind: Kind::Match(
                Box::new(self.expr(input)?),
                vec![
                    crate::MatchArm {
                        pattern: crate::Pattern::Class(
                            self.class(source, variant(LangItem::ResultOk)?, span)?,
                            vec![("item0".into(), crate::Pattern::Binding(ok.clone(), None))],
                        ),
                        guard: None,
                        body: crate::ArmBody::Value(local(&ok, value_ty)),
                    },
                    crate::MatchArm {
                        pattern: crate::Pattern::Class(
                            self.class(source, variant(LangItem::ResultErr)?, span)?,
                            err_bind,
                        ),
                        guard: None,
                        body: crate::ArmBody::Value(otherwise),
                    },
                ],
            ),
        };
        Ok(if setup.is_empty() {
            matched.kind
        } else {
            Kind::Block(setup, Box::new(matched))
        })
    }

    /// `input.map(f)` / `input.map_err(f)` on a `Result`.
    fn result_map(
        &self,
        input: &hir::Expr<'_>,
        mapper: &hir::Expr<'_>,
        errors: bool,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        use rustc_middle::ty;
        let span = call.span;
        let tag = call.hir_id.local_id.as_u32();
        let source = self.specialize(self.types.expr_ty(input), span)?;
        let target = self.specialize(self.types.expr_ty(call), span)?;
        // Lowering a type declares the classes of its variants.
        self.ty(source, span)?;
        let (ty::Adt(_, from), ty::Adt(_, to)) = (source.kind(), target.kind()) else {
            return Err(self.error(span, "Result map"));
        };
        let variant = |item| {
            let id = self
                .tcx
                .lang_items()
                .get(item)
                .ok_or_else(|| self.error(span, "missing lang item"))?;
            Ok::<_, String>(hir::def::Res::Def(DefKind::Variant, id))
        };
        let result = self.ty(target, span)?;
        let mut arms = Vec::new();
        for (item, index, mapped) in [
            (LangItem::ResultOk, 0, !errors),
            (LangItem::ResultErr, 1, errors),
        ] {
            let (input_ty, output_ty) = (from.type_at(index), to.type_at(index));
            let name = format!("__port_mapped_{tag}_{index}");
            let (bind, value) = if input_ty.is_unit() {
                if mapped {
                    return Err(self.error(span, "unit Result map"));
                }
                (Vec::new(), None)
            } else {
                let value = local(&name, self.ty(input_ty, span)?);
                (
                    vec![("item0".into(), crate::Pattern::Binding(name, None))],
                    Some(value),
                )
            };
            let value = match value {
                Some(value) if mapped => {
                    if output_ty.is_unit() {
                        return Err(self.error(span, "unit Result map"));
                    }
                    Some(self.apply_callable(mapper, value, &self.ty(output_ty, span)?)?)
                }
                other => other,
            };
            arms.push(crate::MatchArm {
                pattern: crate::Pattern::Class(self.class(source, variant(item)?, span)?, bind),
                guard: None,
                body: crate::ArmBody::Value(Expr {
                    ty: result.clone(),
                    kind: Kind::Construct(
                        self.class(target, variant(item)?, span)?,
                        value.map(|v| ("item0".into(), v)).into_iter().collect(),
                    ),
                }),
            });
        }
        Ok(Kind::Match(Box::new(self.expr(input)?), arms))
    }

    /// `items.take_while(predicate)`, collected eagerly: the predicate runs
    /// on the same prefix as for a consumer that exhausts the adapter, up to
    /// and including the first element it rejects.
    fn take_while(
        &self,
        items: &hir::Expr<'_>,
        predicate: &hir::Expr<'_>,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let items = self.expr(items)?;
        let element = match &items.ty {
            Type::Array(element) => (**element).clone(),
            Type::Bytes => Type::Byte,
            Type::IntVec => Type::Int,
            _ => return Err(self.error(call.span, "take_while over a non-sequence")),
        };
        let sequence = items.ty.clone();
        let tag = call.hir_id.local_id.as_u32();
        let (source, prefix, item) = (
            format!("__port_items_{tag}"),
            format!("__port_prefix_{tag}"),
            format!("__port_item_{tag}"),
        );
        let keep = self.apply_callable(predicate, local(&item, element.clone()), &Type::Bool)?;
        Ok(Kind::Block(
            vec![
                Stmt::Let(source.clone(), items),
                Stmt::Let(
                    prefix.clone(),
                    Expr {
                        ty: sequence.clone(),
                        kind: Kind::Array(Vec::new()),
                    },
                ),
                Stmt::For {
                    index: None,
                    item: item.clone(),
                    items: local(&source, sequence.clone()),
                    body: vec![
                        Stmt::If(
                            Expr {
                                ty: Type::Bool,
                                kind: Kind::Not(Box::new(keep)),
                            },
                            vec![Stmt::Break],
                        ),
                        Stmt::Push(local(&prefix, sequence.clone()), local(&item, element)),
                    ],
                },
            ],
            Box::new(local(&prefix, sequence)),
        ))
    }

    /// `a.checked_add(b)`, `a.checked_sub(b)` or `a.checked_mul(b)` on any
    /// integer type. BAML arithmetic wraps at 64 bits: narrower types check
    /// their bounds after detecting 64-bit wrapping, and `u64` compares the
    /// operands' unsigned values.
    fn checked_arithmetic(
        &self,
        operator: &'static str,
        a: &hir::Expr<'_>,
        b: &hir::Expr<'_>,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let operand = self.specialize(self.types.expr_ty(a), call.span)?.peel_refs();
        let (bits, signed) = crate::int_layout(operand)
            .ok_or_else(|| self.error(call.span, "checked arithmetic operand"))?;
        let tag = call.hir_id.local_id.as_u32();
        let names = [
            format!("__port_lhs_{tag}"),
            format!("__port_rhs_{tag}"),
            format!("__port_value_{tag}"),
        ];
        let var = |i: usize| local(&names[i], Type::Int);
        let (x, y, value) = (|| var(0), || var(1), || var(2));
        // Comparing with the sign bit flipped orders values as unsigned.
        let unsigned = |v: Expr| arithmetic("^", v, signed_int(i64::MIN.into()));
        let negative = |v: Expr| condition("<", v, signed_int(0));
        let wrapped = match (operator, signed || bits < 64) {
            ("+", true) => negative(arithmetic(
                "&",
                arithmetic("^", x(), value()),
                arithmetic("^", y(), value()),
            )),
            ("-", true) => negative(arithmetic(
                "&",
                arithmetic("^", x(), y()),
                arithmetic("^", x(), value()),
            )),
            ("+", false) => condition("<", unsigned(value()), unsigned(x())),
            ("-", false) => condition("<", unsigned(x()), unsigned(y())),
            ("*", true) => condition(
                "&&",
                condition("!=", x(), signed_int(0)),
                condition(
                    "||",
                    condition(
                        "&&",
                        condition("==", x(), signed_int(-1)),
                        condition("==", y(), signed_int(i64::MIN.into())),
                    ),
                    condition("!=", arithmetic("/", value(), x()), y()),
                ),
            ),
            // `y >u u64::MAX / x`; for `0 < x < 2^63` the quotient is
            // `2 * (MAX / x) + (2 * (MAX % x) + 1 >= x)` in signed terms.
            ("*", false) => {
                let max = || signed_int(i64::MAX.into());
                let quotient = select(
                    negative(x()),
                    signed_int(1),
                    arithmetic(
                        "+",
                        arithmetic("*", signed_int(2), arithmetic("/", max(), x())),
                        select(
                            condition(
                                ">=",
                                arithmetic(
                                    "+",
                                    arithmetic("*", signed_int(2), arithmetic("%", max(), x())),
                                    signed_int(1),
                                ),
                                x(),
                            ),
                            signed_int(1),
                            signed_int(0),
                        ),
                    ),
                );
                condition(
                    "&&",
                    condition("!=", x(), signed_int(0)),
                    condition("<", unsigned(quotient), unsigned(y())),
                )
            }
            _ => return Err(self.error(call.span, "checked operator")),
        };
        let overflow = match int_bounds(bits, signed) {
            Some((min, max)) if bits < 64 => condition(
                "||",
                wrapped,
                condition(
                    "||",
                    condition("<", value(), signed_int(min.into())),
                    condition(">", value(), signed_int(max.into())),
                ),
            ),
            _ => wrapped,
        };
        let result = Type::Optional(Box::new(Type::Int));
        Ok(Kind::Block(
            vec![
                Stmt::Let(names[0].clone(), self.expr(a)?),
                Stmt::Let(names[1].clone(), self.expr(b)?),
                Stmt::Let(names[2].clone(), arithmetic(operator, x(), y())),
            ],
            Box::new(select(
                overflow,
                Expr {
                    ty: result.clone(),
                    kind: Kind::Null,
                },
                Expr {
                    ty: result,
                    kind: value().kind,
                },
            )),
        ))
    }

    /// `text.parse::<T>()` for an integer `T`, following `T::from_str`: an
    /// optional sign, then decimal digits, failing with the first problem
    /// found from the left.
    fn parse_int(&self, call: &hir::Expr<'_>, result: &Type) -> Result<Kind> {
        use rustc_middle::ty;
        let span = call.span;
        let E::MethodCall(_, receiver, [], _) = call.kind else {
            return Err(self.error(span, "parse call"));
        };
        let target = self.specialize(self.types.expr_ty(call), span)?;
        let ty::Adt(_, args) = target.kind() else {
            return Err(self.error(span, "parse result"));
        };
        let error_is_int = matches!(args.type_at(1).kind(), ty::Adt(def, _)
            if self.builtins.types.get(&def.did()) == Some(&Adt::ParseIntError));
        let (bits, signed) = crate::int_layout(args.type_at(0))
            .filter(|_| error_is_int)
            .ok_or_else(|| self.error(span, &format!("parse into `{target}`")))?;
        let variant = |item| -> Result<String> {
            let id = self
                .tcx
                .lang_items()
                .get(item)
                .ok_or_else(|| self.error(span, "missing Result variant"))?;
            self.class(target, hir::def::Res::Def(DefKind::Variant, id), span)
        };
        let (ok, err) = (variant(LangItem::ResultOk)?, variant(LangItem::ResultErr)?);
        let name = format!(
            "__port_parse_{}",
            crate::encode::digest(&result.baml().to_string())
        );
        if !self.instances.borrow().helpers.contains_key(&name) {
            let body = self.parse_int_body(bits, signed, result, &ok, &err)?;
            self.instances.borrow_mut().helpers.insert(
                name.clone(),
                crate::Function {
                    name: name.clone(),
                    params: vec![("text".into(), Type::String)],
                    result: result.clone(),
                    body,
                },
            );
        }
        Ok(Kind::Call(name, vec![self.expr(receiver)?]))
    }

    fn parse_int_body(
        &self,
        bits: u64,
        signed: bool,
        result: &Type,
        ok: &str,
        err: &str,
    ) -> Result<Vec<Stmt>> {
        let bytes = || local("bytes", Type::Bytes);
        let var = |name: &str| local(name, Type::Int);
        let fail = |kind: &str| {
            let error = Expr {
                ty: self.ty_parse_int_error(),
                kind: Kind::Construct(
                    PARSE_INT_ERROR.into(),
                    vec![(
                        "kind".into(),
                        Expr {
                            ty: Type::String,
                            kind: Kind::String(kind.into()),
                        },
                    )],
                ),
            };
            Stmt::Return(Expr {
                ty: result.clone(),
                kind: Kind::Construct(err.into(), vec![("item0".into(), error)]),
            })
        };
        let at = |index: Expr| Expr {
            ty: Type::Byte,
            kind: Kind::Index(Box::new(bytes()), Box::new(index)),
        };
        let boolean = |value| Expr {
            ty: Type::Bool,
            kind: Kind::Bool(value),
        };
        let mut sign = vec![Stmt::If(
            condition("==", at(signed_int(0)), signed_int(b'+'.into())),
            vec![Stmt::Assign(var("i"), signed_int(1))],
        )];
        if signed {
            sign = vec![Stmt::IfElse(
                condition("==", at(signed_int(0)), signed_int(b'-'.into())),
                vec![
                    Stmt::Assign(var("i"), signed_int(1)),
                    Stmt::Assign(local("negative", Type::Bool), boolean(true)),
                ],
                sign,
            )];
        }
        // Accumulate toward the sign so that the minimum stays reachable.
        // Before each step, `value` is in range and so is `MIN / 10`.
        let digit = || var("digit");
        let step = |toward: &'static str, limit: Expr, kind: &str| {
            vec![
                Stmt::If(
                    condition(
                        if toward == "+" { ">" } else { "<" },
                        var("value"),
                        limit,
                    ),
                    vec![fail(kind)],
                ),
                Stmt::Assign(
                    var("value"),
                    arithmetic(toward, arithmetic("*", var("value"), signed_int(10)), digit()),
                ),
            ]
        };
        let positive_limit = match int_bounds(bits, signed) {
            Some((_, max)) => arithmetic("/", arithmetic("-", signed_int(max.into()), digit()), signed_int(10)),
            // `(u64::MAX - digit) / 10`.
            None => arithmetic(
                "-",
                signed_int((u64::MAX / 10).into()),
                select(condition(">", digit(), signed_int(5)), signed_int(1), signed_int(0)),
            ),
        };
        let accumulate = if let Some((min, _)) = int_bounds(bits, signed)
            && signed
        {
            vec![Stmt::IfElse(
                local("negative", Type::Bool),
                step(
                    "-",
                    arithmetic("/", arithmetic("+", signed_int(min.into()), digit()), signed_int(10)),
                    "NegOverflow",
                ),
                step("+", positive_limit, "PosOverflow"),
            )]
        } else {
            step("+", positive_limit, "PosOverflow")
        };
        let mut body = vec![
            Stmt::Let(
                "bytes".into(),
                Expr {
                    ty: Type::Bytes,
                    kind: Kind::Utf8Bytes(Box::new(local("text", Type::String))),
                },
            ),
            Stmt::Let(
                "length".into(),
                Expr {
                    ty: Type::Int,
                    kind: Kind::Length(Box::new(bytes())),
                },
            ),
            Stmt::If(condition("==", var("length"), signed_int(0)), vec![fail("Empty")]),
            Stmt::Let("i".into(), signed_int(0)),
            Stmt::Let("negative".into(), boolean(false)),
        ];
        body.extend(sign);
        body.push(Stmt::If(
            condition("==", var("i"), var("length")),
            vec![fail("InvalidDigit")],
        ));
        body.push(Stmt::Let("value".into(), signed_int(0)));
        let mut each = vec![
            Stmt::Let("digit".into(), arithmetic("-", at(var("i")), signed_int(b'0'.into()))),
            Stmt::If(
                condition(
                    "||",
                    condition("<", digit(), signed_int(0)),
                    condition(">", digit(), signed_int(9)),
                ),
                vec![fail("InvalidDigit")],
            ),
        ];
        each.extend(accumulate);
        each.push(Stmt::Update("i".into(), "+=", signed_int(1)));
        body.push(Stmt::While(condition("<", var("i"), var("length")), each));
        body.push(Stmt::Return(Expr {
            ty: result.clone(),
            kind: Kind::Construct(ok.into(), vec![("item0".into(), var("value"))]),
        }));
        Ok(body)
    }

    pub(super) fn ty_parse_int_error(&self) -> Type {
        self.instances
            .borrow_mut()
            .declarations
            .entry(PARSE_INT_ERROR.into())
            .or_insert_with(|| crate::Declaration::Class(vec![("kind".into(), Type::String)]));
        Type::Named(PARSE_INT_ERROR.into())
    }

    /// `r.ok()`: the `Ok` payload as `Some`, discarding any error.
    fn result_ok(&self, input: &hir::Expr<'_>, result: &Type, call: &hir::Expr<'_>) -> Result<Kind> {
        use rustc_middle::ty;
        let span = call.span;
        let source = self.specialize(self.types.expr_ty(input), span)?;
        // Lowering a type declares the classes of its variants.
        self.ty(source, span)?;
        let ty::Adt(_, args) = source.kind() else {
            return Err(self.error(span, "Result::ok receiver"));
        };
        let id = self
            .tcx
            .lang_items()
            .get(LangItem::ResultOk)
            .ok_or_else(|| self.error(span, "missing lang item"))?;
        let class = self.class(source, hir::def::Res::Def(DefKind::Variant, id), span)?;
        let payload_ty = args.type_at(0);
        let name = format!("__port_ok_{}", call.hir_id.local_id.as_u32());
        let (bind, payload) = if payload_ty.is_unit() {
            (Vec::new(), None)
        } else {
            (
                vec![("item0".into(), crate::Pattern::Binding(name.clone(), None))],
                Some(local(&name, self.ty(payload_ty, span)?)),
            )
        };
        let some = match (self.some_payload(result), payload) {
            (Some((boxed, _)), payload) => Kind::Construct(
                boxed,
                payload.map(|v| ("value".into(), v)).into_iter().collect(),
            ),
            (None, Some(payload)) => payload.kind,
            (None, None) => return Err(self.error(span, "unit Result::ok")),
        };
        let arm = |pattern, kind| crate::MatchArm {
            pattern,
            guard: None,
            body: crate::ArmBody::Value(Expr {
                ty: result.clone(),
                kind,
            }),
        };
        Ok(Kind::Match(
            Box::new(self.expr(input)?),
            vec![
                arm(crate::Pattern::Class(class, bind), some),
                arm(crate::Pattern::Wildcard, Kind::Null),
            ],
        ))
    }

    pub(super) fn is_anyhow(&self, t: rustc_middle::ty::Ty<'tcx>) -> bool {
        matches!(t.peel_refs().kind(), rustc_middle::ty::Adt(def, _)
            if self.builtins.types.get(&def.did()) == Some(&Adt::AnyhowError))
    }

    /// `xs.reverse()` swaps in place so every holder of `xs` sees it.
    fn reverse_in_place(&self, items: &hir::Expr<'_>, call: &hir::Expr<'_>) -> Result<Kind> {
        let items = self.expr(items)?;
        let element = match &items.ty {
            Type::Array(element) => (**element).clone(),
            Type::IntVec => Type::Int,
            _ => return Err(self.error(call.span, "reversed sequence")),
        };
        let tag = call.hir_id.local_id.as_u32();
        let (xs, i, j, t) = (
            format!("__port_rev_{tag}"),
            format!("__port_rev_i_{tag}"),
            format!("__port_rev_j_{tag}"),
            format!("__port_rev_t_{tag}"),
        );
        let ty = items.ty.clone();
        let int = |n| Expr {
            ty: Type::Int,
            kind: Kind::Integer(n),
        };
        let at = |k: &str| Expr {
            ty: element.clone(),
            kind: Kind::Index(Box::new(local(&xs, ty.clone())), Box::new(local(k, Type::Int))),
        };
        let binary = |op, a, b| Expr {
            ty: Type::Int,
            kind: Kind::Binary(op, Box::new(a), Box::new(b)),
        };
        Ok(Kind::Block(
            vec![
                Stmt::Let(xs.clone(), items),
                Stmt::Let(i.clone(), int(0)),
                Stmt::Let(
                    j.clone(),
                    binary(
                        "-",
                        Expr {
                            ty: Type::Int,
                            kind: Kind::Length(Box::new(local(&xs, ty.clone()))),
                        },
                        int(1),
                    ),
                ),
                Stmt::While(
                    Expr {
                        ty: Type::Bool,
                        kind: Kind::Binary(
                            "<",
                            Box::new(local(&i, Type::Int)),
                            Box::new(local(&j, Type::Int)),
                        ),
                    },
                    vec![
                        Stmt::Let(t.clone(), at(&i)),
                        Stmt::Assign(at(&i), at(&j)),
                        Stmt::Assign(at(&j), local(&t, element.clone())),
                        Stmt::Update(i.clone(), "+=", int(1)),
                        Stmt::Update(j.clone(), "-=", int(1)),
                    ],
                ),
            ],
            Box::new(Expr {
                ty: Type::Unit,
                kind: Kind::Null,
            }),
        ))
    }

    pub(super) fn builtin_call(
        &self,
        id: DefId,
        args: &[&hir::Expr<'_>],
        result: &Type,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let span = call.span;
        let unsupported = || self.error(span, &self.tcx.def_path_str(id));
        let op = self
            .builtins
            .calls
            .get(&id)
            .copied()
            .ok_or_else(unsupported)?;
        if let Builtin::Time(op) = op {
            return self.time_call(op, args, span);
        }
        if matches!(op, Builtin::IterMax | Builtin::IterMin | Builtin::IterSum)
            && let [iter] = args
            && let Some(kind) = self.drain(op, iter, result)?
        {
            return Ok(kind);
        }
        let child = |e| self.expr(e).map(Box::new);
        let [first, rest @ ..] = args else {
            if op == Builtin::StringNew {
                return Ok(Kind::String(String::new()));
            }
            // `OsString::new()` and `PathBuf::new()` are empty byte strings.
            if matches!(op, Builtin::OsStrNew | Builtin::PathNew) && *result == Type::Bytes {
                return Ok(Kind::Array(Vec::new()));
            }
            if op == Builtin::MapNew {
                return Ok(Kind::EmptyMap);
            }
            if op == Builtin::OnceNew {
                return Ok(Kind::Null);
            }
            if op == Builtin::SetNew {
                return Ok(Kind::Array(Vec::new()));
            }
            return if op == Builtin::VecNew
                && matches!(result, Type::Bytes | Type::Array(_) | Type::IntVec)
            {
                Ok(Kind::Array(Vec::new()))
            } else {
                Err(unsupported())
            };
        };
        let second = || rest.first().copied().ok_or_else(unsupported);
        match op {
            Builtin::PathNew | Builtin::OsStrNew | Builtin::OsBytes | Builtin::AsRef => {
                // Unix paths are byte strings. Only erase standard conversions;
                // a user-defined AsRef implementation can do arbitrary work.
                let src = self
                    .specialize(self.types.expr_ty(first), span)?
                    .peel_refs();
                let dst = self.specialize(self.types.expr_ty(call), span)?.peel_refs();
                let is_os = |t: rustc_middle::ty::Ty<'_>| matches!(t.kind(),rustc_middle::ty::Adt(def,_) if matches!(self.builtins.types.get(&def.did()),Some(Adt::UnixPath | Adt::UnixOsStr)));
                if is_os(dst) && src.is_str() {
                    Ok(Kind::Utf8Bytes(child(first)?))
                } else if (is_os(src) && is_os(dst))
                    || (op == Builtin::OsBytes && (is_os(src) || is_os(dst)))
                {
                    Ok(self.expr(first)?.kind)
                } else if dst.is_str()
                    && (src.is_str()
                        || matches!(src.kind(), rustc_middle::ty::Adt(def, _)
                            if self.builtins.types.get(&def.did()) == Some(&Adt::String)))
                {
                    // `str` and `String` both lower to a BAML string.
                    Ok(self.expr(first)?.kind)
                } else {
                    Err(unsupported())
                }
            }
            Builtin::First | Builtin::Last | Builtin::FirstMut | Builtin::LastMut => {
                let input = self.expr(first)?;
                // A mutable borrow of a shared element is the element itself.
                if matches!(op, Builtin::FirstMut | Builtin::LastMut)
                    && !matches!(&input.ty, Type::Array(element) if crate::by_reference(element))
                {
                    return Err(unsupported());
                }
                if matches!(input.ty, Type::Bytes | Type::Bytes16) {
                    return Ok(Kind::ByteEnd(Box::new(input), op == Builtin::Last));
                }
                let (Type::Array(element), Type::Optional(_)) = (&input.ty, result) else {
                    return Err(unsupported());
                };
                if self.some_payload(result).is_some() {
                    return Err(unsupported());
                }
                let element = (**element).clone();
                let name = format!("__port_items_{}", call.hir_id.local_id.as_u32());
                let items = || local(&name, input.ty.clone());
                let length = || Expr {
                    ty: Type::Int,
                    kind: Kind::Length(Box::new(items())),
                };
                let int = |n| Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(n),
                };
                let index = if matches!(op, Builtin::Last | Builtin::LastMut) {
                    Expr {
                        ty: Type::Int,
                        kind: Kind::Binary("-", Box::new(length()), Box::new(int(1))),
                    }
                } else {
                    int(0)
                };
                let nonempty = Expr {
                    ty: Type::Bool,
                    kind: Kind::Binary(">", Box::new(length()), Box::new(int(0))),
                };
                let item = Expr {
                    ty: element,
                    kind: Kind::Index(Box::new(items()), Box::new(index)),
                };
                let none = Expr {
                    ty: result.clone(),
                    kind: Kind::Null,
                };
                Ok(Kind::Block(
                    vec![Stmt::Let(name.clone(), input)],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: Kind::Select(Box::new(nonempty), Box::new(item), Box::new(none)),
                    }),
                ))
            }
            Builtin::Reverse => {
                let input = self.expr(first)?;
                if !matches!(input.ty, Type::Array(_) | Type::IntVec | Type::Bytes) {
                    return Err(unsupported());
                }
                Ok(Kind::Method(Box::new(input), "reverse", vec![]))
            }
            Builtin::IsSomeAnd => self.map_option(first, None, second()?, result),
            Builtin::StartsWith | Builtin::StripPrefix => {
                let data = self.expr(first)?;
                let prefix = self.expr(second()?)?;
                if !matches!(data.ty, Type::Bytes | Type::Bytes16)
                    || !matches!(prefix.ty, Type::Bytes | Type::Bytes16)
                {
                    return Err(unsupported());
                }
                Ok(Kind::BytePrefix(
                    Box::new(data),
                    Box::new(prefix),
                    op == Builtin::StripPrefix,
                ))
            }
            Builtin::BorrowBytes | Builtin::CopyBytes => {
                let input = self.expr(first)?;
                match input.ty {
                    Type::String => Ok(Kind::Utf8Bytes(Box::new(input))),
                    Type::Bytes | Type::Bytes16 if op == Builtin::BorrowBytes => Ok(input.kind),
                    Type::Bytes | Type::Bytes16 => Ok(Kind::Slice(Box::new(input), None, None)),
                    _ => Err(unsupported()),
                }
            }
            Builtin::CowIntoOwned if *result == Type::Bytes => {
                let data = self.byte_value(first)?;
                Ok(Kind::Slice(Box::new(data), None, None))
            }
            // A text `Cow` is its string; see `Lower::ty`.
            Builtin::CowIntoOwned if *result == Type::String => Ok(self.expr(first)?.kind),
            Builtin::CowIntoOwned => Err(unsupported()),
            Builtin::Format => Ok(self.format_arguments(first)?.kind),
            Builtin::Print | Builtin::EPrint => Ok(Kind::Call(
                if op == Builtin::Print {
                    "baml.io.print"
                } else {
                    "baml.io.eprint"
                }
                .into(),
                vec![self.format_arguments(first)?],
            )),
            Builtin::MustUse => Ok(self.expr(first)?.kind),
            Builtin::ToString => Ok(self.display_string(first)?.kind),
            Builtin::OnceGetOrInit => Ok(Kind::Invoke(child(second()?)?, Vec::new())),
            Builtin::LazyNew => Ok(self.expr(first)?.kind),
            Builtin::LazyForce => Ok(Kind::Invoke(child(first)?, Vec::new())),
            Builtin::ResultUnwrapOr | Builtin::ResultUnwrapOrElse => {
                self.result_unwrap_or(first, second()?, op == Builtin::ResultUnwrapOrElse, call)
            }
            Builtin::ResultMap | Builtin::ResultMapErr => {
                self.result_map(first, second()?, op == Builtin::ResultMapErr, call)
            }
            Builtin::TextMethod(method) => {
                let mut values = Vec::new();
                for arg in std::iter::once(first).chain(rest) {
                    values.push(self.expr(arg)?);
                }
                // Patterns may be a `char`, `&str` or `String`, which all
                // lower to strings; closures and char sets do not.
                let mut receiver = values.remove(0);
                // The ASCII predicates on `u8` agree with those on the char
                // of the same code point.
                if receiver.ty == Type::Byte && values.is_empty() {
                    receiver = byte_char(receiver);
                }
                if !matches!(receiver.ty, Type::String | Type::Char)
                    || values
                        .iter()
                        .any(|v| !matches!(v.ty, Type::String | Type::Char | Type::Int))
                {
                    return Err(unsupported());
                }
                Ok(Kind::Method(Box::new(receiver), method, values))
            }
            Builtin::AnyhowFormatErr => Ok(anyhow_error(self.format_arguments(first)?, Vec::new())),
            Builtin::AnyhowMsg => Ok(anyhow_error(self.display_string(first)?, Vec::new())),
            // `(&error).anyhow_kind().new(error)`: the kind only picks a
            // constructor by autoref specialization.
            Builtin::AnyhowKindNew => Ok(anyhow_error(self.display_string(second()?)?, Vec::new())),
            Builtin::AnyhowContext | Builtin::AnyhowWithContext => {
                self.anyhow_context(first, second()?, op == Builtin::AnyhowWithContext, call)
            }
            Builtin::FormatterWriteStr | Builtin::FormatterWriteFmt | Builtin::DisplayFmt => {
                let (slot, text) = match op {
                    Builtin::FormatterWriteStr => (*first, self.expr(second()?)?),
                    Builtin::FormatterWriteFmt => (*first, self.format_arguments(second()?)?),
                    _ => (second()?, self.display_string(first)?),
                };
                if text.ty != Type::String {
                    return Err(unsupported());
                }
                self.append_to_formatter(slot, text, call)
            }
            Builtin::Join
                if self.ty(self.types.expr_ty(first), span)?
                    == Type::Array(Box::new(Type::String)) =>
            {
                Ok(Kind::Method(
                    child(first)?,
                    "join",
                    vec![self.expr(second()?)?],
                ))
            }
            Builtin::OptionIsSome
            | Builtin::OptionIsNone
            | Builtin::OptionUnwrap
            | Builtin::OptionExpect
            | Builtin::OptionUnwrapOrDefault
            | Builtin::UnwrapOr => self.option_method(first, op, rest.first().copied(), result),
            Builtin::Identity => Ok(self.expr(first)?.kind),
            Builtin::NonZeroNew => {
                let name = format!("__port_nonzero_{}", call.hir_id.local_id.as_u32());
                let value = self.expr(first)?;
                let held = local(&name, value.ty.clone());
                let zero = Expr {
                    ty: Type::Bool,
                    kind: Kind::Binary(
                        "==",
                        Box::new(local(&name, value.ty.clone())),
                        Box::new(Expr {
                            ty: Type::Int,
                            kind: Kind::Integer(0),
                        }),
                    ),
                };
                let none = Expr {
                    ty: result.clone(),
                    kind: Kind::Null,
                };
                Ok(Kind::Block(
                    vec![Stmt::Let(name, value)],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: Kind::Select(Box::new(zero), Box::new(none), Box::new(held)),
                    }),
                ))
            }
            // BAML ints wrap at 64 bits; narrower results keep their low bits.
            Builtin::WrappingAdd | Builtin::WrappingSub | Builtin::WrappingMul => {
                let operator = match op {
                    Builtin::WrappingAdd => "+",
                    Builtin::WrappingSub => "-",
                    _ => "*",
                };
                let sum = Expr {
                    ty: Type::Int,
                    kind: Kind::Binary(operator, child(first)?, child(second()?)?),
                };
                let to = crate::int_layout(self.specialize(self.types.expr_ty(call), span)?)
                    .ok_or_else(unsupported)?;
                Ok(crate::int_cast(sum, (64, true), to))
            }
            // The capacity is only a hint.
            Builtin::MapNew => Ok(Kind::EmptyMap),
            Builtin::MapContains => Ok(Kind::Method(
                child(first)?,
                "has",
                vec![self.expr(second()?)?],
            )),
            Builtin::MapLen => Ok(Kind::Method(child(first)?, "length", vec![])),
            Builtin::MapIsEmpty => Ok(Kind::Binary(
                "==",
                Box::new(Expr {
                    ty: Type::Int,
                    kind: Kind::Method(child(first)?, "length", vec![]),
                }),
                Box::new(Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(0),
                }),
            )),
            Builtin::MapKeys | Builtin::MapValues | Builtin::MapEntries => {
                let method = match op {
                    Builtin::MapKeys => "keys",
                    Builtin::MapValues => "values",
                    _ => "entries",
                };
                let iterator = Expr {
                    ty: result.clone(),
                    kind: Kind::Method(child(first)?, method, vec![]),
                };
                Ok(Kind::Method(Box::new(iterator), "collect", vec![]))
            }
            Builtin::MapInsert | Builtin::MapGet | Builtin::MapRemove => {
                self.map_access(first, op, rest, result)
            }
            Builtin::EntryOrInsert | Builtin::EntryOrInsertWith | Builtin::EntryOrDefault => {
                self.entry_or(first, op, rest.first().copied(), result)
            }
            Builtin::Peekable => {
                let Type::Named(class) = result else {
                    return Err(unsupported());
                };
                let index = Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(0),
                };
                Ok(Kind::Construct(
                    class.clone(),
                    vec![("items".into(), self.expr(first)?), ("index".into(), index)],
                ))
            }
            Builtin::PeekableNext | Builtin::PeekablePeek | Builtin::PeekableClone => {
                self.peekable_method(first, op, result)
            }
            Builtin::Escape
            | Builtin::Unescape
            | Builtin::StringNew
            | Builtin::Join
            | Builtin::StringPush
            | Builtin::StringClear
            | Builtin::SliceIterMut
            | Builtin::IterMax
            | Builtin::IterMin
            | Builtin::IterSum
            | Builtin::IterTake
            | Builtin::MapEntry
            | Builtin::WriteFmt => Err(unsupported()),
            Builtin::Min | Builtin::Max => {
                if *result != Type::Int {
                    return Err(unsupported());
                }
                let (a, b) = (child(first)?, child(second()?)?);
                Ok(if op == Builtin::Min {
                    Kind::Min(a, b)
                } else {
                    Kind::Max(a, b)
                })
            }
            Builtin::From => {
                let t = self.specialize(self.types.expr_ty(first), span)?;
                let dest = self.specialize(self.types.expr_ty(call), span)?;
                self.convert(self.expr(first)?, t, dest, result)
                    .ok_or_else(unsupported)
            }
            Builtin::Into => {
                // The blanket Into implementation delegates to From<T> for U.
                let from = self.builtins.from.ok_or_else(unsupported)?;
                let src = self.specialize(self.types.expr_ty(first), span)?;
                let dest = self.specialize(self.types.expr_ty(call), span)?;
                let args = self.tcx.mk_args(&[dest.into(), src.into()]);
                let instance =
                    Instance::try_resolve(self.tcx, TypingEnv::fully_monomorphized(), from, args)
                        .ok()
                        .flatten()
                        .ok_or_else(unsupported)?;
                if self.transpiled(instance) {
                    self.call(instance, vec![self.expr(first)?])
                } else {
                    self.convert(self.expr(first)?, src, dest, result)
                        .ok_or_else(unsupported)
                }
            }
            Builtin::Chars => Ok(Kind::Chars(child(first)?)),
            Builtin::StrEmpty => Ok(Kind::IsEmpty(child(first)?)),
            Builtin::SliceToVec if *result == Type::Bytes => {
                Ok(Kind::Slice(child(first)?, None, None))
            }
            // A shallow copy duplicates Copy and immutable string elements
            // exactly; other elements would need their own Clone impls.
            Builtin::SliceToVec
                if matches!(result, Type::Array(_) | Type::IntVec)
                    && self.shallow_elements(first)? =>
            {
                Ok(Kind::Slice(child(first)?, None, None))
            }
            Builtin::SliceToVec => Err(unsupported()),
            // Standard `Clone` impls: BAML values copy on assignment, and a
            // shallow copy of an array clones Copy and string elements.
            Builtin::CloneValue if immutable_value(result) => Ok(self.expr(first)?.kind),
            Builtin::CloneValue
                if matches!(result, Type::Array(_) | Type::IntVec | Type::Bytes)
                    && self.shallow_elements(first)? =>
            {
                Ok(Kind::Slice(child(first)?, None, None))
            }
            Builtin::CloneValue => self
                .value_clone(self.types.expr_ty(call), self.expr(first)?, span)?
                .map(|copy| copy.kind)
                .ok_or_else(unsupported),
            Builtin::SliceEmpty => Ok(Kind::Binary(
                "==",
                Box::new(Expr {
                    ty: Type::Int,
                    kind: Kind::Length(Box::new(self.byte_value(first)?)),
                }),
                Box::new(Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(0),
                }),
            )),
            // BAML orders integers, booleans and strings as Rust does; UTF-8
            // byte order is code point order.
            Builtin::SliceSort => {
                let items = self.expr(first)?;
                if !matches!(&items.ty, Type::IntVec | Type::Bytes)
                    && !matches!(&items.ty, Type::Array(element)
                        if matches!(**element, Type::Int | Type::Byte | Type::Bool | Type::String | Type::Char))
                {
                    return Err(unsupported());
                }
                Ok(Kind::Method(Box::new(items), "sort", vec![]))
            }
            Builtin::SortByKey => Ok(Kind::Method(
                child(first)?,
                "sort_by_key",
                vec![self.expr(second()?)?],
            )),
            Builtin::ResultOk => {
                if let E::MethodCall(_, items, [key, projection], _) = first.kind
                    && self.builtin(first) == Some(Builtin::BinarySearchByKey)
                {
                    Ok(Kind::BinarySearch(
                        child(items)?,
                        child(key)?,
                        child(projection)?,
                    ))
                } else {
                    self.result_ok(first, result, call)
                }
            }
            Builtin::StrBytes => Ok(Kind::Utf8Bytes(child(first)?)),
            Builtin::StrLen => Ok(Kind::Method(child(first)?, "byte_length", vec![])),
            Builtin::Abs => Ok(Kind::Abs(child(first)?)),
            Builtin::Count | Builtin::SliceLen => Ok(Kind::Length(child(first)?)),
            Builtin::SliceGet => {
                let index = self.expr(second()?)?;
                if index.ty != Type::Int {
                    return Err(unsupported());
                }
                Ok(Kind::Get(child(first)?, Box::new(index)))
            }
            Builtin::MapOr => {
                let [default, mapper] = rest else {
                    return Err(unsupported());
                };
                self.map_option(first, Some(default), mapper, result)
            }
            Builtin::Map => self.map_option(first, None, second()?, result),
            Builtin::IsOk | Builtin::IsErr | Builtin::UnwrapErr => {
                self.result_method(first, op, result)
            }
            Builtin::Expect | Builtin::Unwrap => {
                let input = match first.kind {
                    E::Call(fun, [input])
                        if matches!(
                            self.builtin(fun),
                            Some(Builtin::FromUtf8 | Builtin::StringFromUtf8)
                        ) =>
                    {
                        input
                    }
                    E::MethodCall(_, input, [], _)
                        if self.builtin(first) == Some(Builtin::StringFromUtf8) =>
                    {
                        input
                    }
                    _ => return self.result_method(first, op, result),
                };
                if op == Builtin::Unwrap || matches!(second()?.kind, E::Lit(_)) {
                    let bytes = Expr {
                        ty: Type::Bytes,
                        kind: Kind::StaticCall("uint8array", "from_array", vec![self.expr(input)?]),
                    };
                    Ok(Kind::StaticCall("string", "from_utf8", vec![bytes]))
                } else {
                    Err(unsupported())
                }
            }
            // `text.parse::<F>()` is `F::from_str(text)`.
            Builtin::Parse if let Some(instance) = self.from_str(call)? => {
                self.call(instance, vec![self.expr(first)?])
            }
            Builtin::Parse => self.parse_int(call, result),
            Builtin::Checked(operator) => self.checked_arithmetic(operator, first, second()?, call),
            Builtin::TakeWhile => self.take_while(first, second()?, call),
            Builtin::OptionOkOr | Builtin::OptionOkOrElse => {
                self.option_ok_or(first, second()?, op == Builtin::OptionOkOrElse, call)
            }
            Builtin::StrSplitAt => {
                // Slicing the UTF-8 bytes panics out of bounds, and decoding
                // a half fails off a character boundary, as Rust panics.
                let tag = call.hir_id.local_id.as_u32();
                let (text, mid) = (format!("__port_text_{tag}"), format!("__port_mid_{tag}"));
                let half = |start: Option<Expr>, end: Option<Expr>| Expr {
                    ty: Type::String,
                    kind: Kind::StaticCall(
                        "string",
                        "from_utf8",
                        vec![Expr {
                            ty: Type::Bytes,
                            kind: Kind::Slice(
                                // `uint8array`, which `int[]` cannot annotate.
                                Box::new(Expr {
                                    ty: Type::Bytes,
                                    kind: Kind::Method(
                                        Box::new(local(&text, Type::String)),
                                        "to_utf8",
                                        vec![],
                                    ),
                                }),
                                start.map(Box::new),
                                end.map(Box::new),
                            ),
                        }],
                    ),
                };
                Ok(Kind::Block(
                    vec![
                        Stmt::Let(text.clone(), self.expr(first)?),
                        Stmt::Let(mid.clone(), self.expr(second()?)?),
                    ],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: Kind::Tuple(vec![
                            half(None, Some(local(&mid, Type::Int))),
                            half(Some(local(&mid, Type::Int)), None),
                        ]),
                    }),
                ))
            }
            Builtin::Collect
                if matches!(result, Type::Array(_) | Type::IntVec | Type::Bytes)
                    && let Some(kind) = self.collect_vec(first, call)? =>
            {
                Ok(kind)
            }
            // These require their surrounding statement, match, or intrinsic signature.
            Builtin::IterMap => self.map_iter(first, second()?, result),
            Builtin::IntoCursor => {
                let Type::Named(class) = result else {
                    return Err(unsupported());
                };
                let value = self.expr(first)?;
                let items = if let Type::Optional(inner) = &value.ty {
                    let rustc_middle::ty::Adt(_, args) =
                        self.specialize(self.types.expr_ty(first), span)?.kind()
                    else {
                        return Err(unsupported());
                    };
                    let items_ty = self.sequence_of(args.type_at(0), span)?;
                    let name = format!("__port_option_{}", call.hir_id.local_id.as_u32());
                    let held = || local(&name, value.ty.clone());
                    let absent = Expr {
                        ty: Type::Bool,
                        kind: Kind::Binary(
                            "==",
                            Box::new(held()),
                            Box::new(Expr { ty: value.ty.clone(), kind: Kind::Null }),
                        ),
                    };
                    let present = Expr {
                        ty: (**inner).clone(),
                        kind: held().kind,
                    };
                    Expr {
                        ty: items_ty.clone(),
                        kind: Kind::Block(
                            vec![Stmt::Let(name.clone(), value)],
                            Box::new(Expr {
                                ty: items_ty.clone(),
                                kind: Kind::Select(
                                    Box::new(absent),
                                    Box::new(Expr { ty: items_ty.clone(), kind: Kind::Array(vec![]) }),
                                    Box::new(Expr { ty: items_ty, kind: Kind::Array(vec![present]) }),
                                ),
                            }),
                        ),
                    }
                } else {
                    value
                };
                let index = Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(0),
                };
                Ok(Kind::Construct(
                    class.clone(),
                    vec![("items".into(), items), ("index".into(), index)],
                ))
            }
            Builtin::CursorRest => {
                let cursor = self.expr(first)?;
                Ok(self.cursor_rest(cursor, call.hir_id.local_id.as_u32())?.kind)
            }
            Builtin::SetNew
            | Builtin::IterCloned
            | Builtin::FromUtf8
            | Builtin::StringFromUtf8
            | Builtin::BinarySearchByKey
            | Builtin::Extend
            | Builtin::Push
            | Builtin::VecLiteral
            | Builtin::VecNew
            | Builtin::Swap
            | Builtin::OnceNew
            | Builtin::Collect
            | Builtin::Enumerate
            | Builtin::SlicePtr
            | Builtin::CellSet
            | Builtin::AtomicStore
            | Builtin::Neon(_)
            | Builtin::Time(_) => Err(unsupported()),
            // Each element is a copy only when BAML copies the value too.
            Builtin::FromElem => {
                let value = self.expr(first)?;
                if !slot_content(&value.ty) {
                    return Err(unsupported());
                }
                Ok(Kind::Call(
                    "baml.Array.filled".into(),
                    vec![self.expr(second()?)?, value],
                ))
            }
            // Capacity is a hint; the argument is still evaluated.
            Builtin::WithCapacity => {
                let empty = match result {
                    Type::String => Kind::String(String::new()),
                    Type::Array(_) | Type::IntVec | Type::Bytes => Kind::Array(Vec::new()),
                    _ => return Err(unsupported()),
                };
                Ok(Kind::Block(
                    vec![Stmt::Eval(self.expr(first)?)],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: empty,
                    }),
                ))
            }
            Builtin::Any | Builtin::All => {
                let items = self.expr(first)?;
                if !matches!(items.ty, Type::Array(_) | Type::IntVec | Type::Bytes | Type::Chars) {
                    return Err(unsupported());
                }
                let method = if op == Builtin::Any { "some" } else { "every" };
                Ok(Kind::Method(Box::new(items), method, vec![self.expr(second()?)?]))
            }
            Builtin::SliceReverse => self.reverse_in_place(first, call),
            Builtin::PoolNew => {
                let mut stmts = Vec::new();
                for arg in &args[..args.len() - 1] {
                    stmts.push(Stmt::Eval(self.expr(arg)?));
                }
                let create = self.expr(args[args.len() - 1])?;
                Ok(if stmts.is_empty() {
                    create.kind
                } else {
                    Kind::Block(stmts, Box::new(create))
                })
            }
            Builtin::IoErrorNew | Builtin::IoErrorOther => {
                let (kind, payload) = if op == Builtin::IoErrorNew {
                    (self.expr(first)?, second()?)
                } else {
                    (
                        Expr {
                            ty: Type::String,
                            kind: Kind::String("Other".into()),
                        },
                        *first,
                    )
                };
                let message = self.expr(payload)?;
                if message.ty != Type::String {
                    return Err(self.error(payload.span, "non-string I/O error payload"));
                }
                Ok(io_error(kind, message))
            }
            Builtin::IoErrorKind => Ok(Kind::Field(child(first)?, "kind".into())),
            Builtin::PoolGet => Ok(Kind::Invoke(child(first)?, Vec::new())),
            Builtin::PoolPut => Ok(Kind::Block(
                vec![Stmt::Eval(self.expr(first)?)],
                Box::new(Expr {
                    ty: Type::Unit,
                    kind: Kind::Null,
                }),
            )),
            Builtin::CellNew => {
                let Type::Named(class) = result else {
                    return Err(unsupported());
                };
                Ok(Kind::Construct(
                    class.clone(),
                    vec![("value".into(), self.expr(first)?)],
                ))
            }
            Builtin::SetInsert | Builtin::SetContains => {
                let set = self.expr(first)?;
                // Elements are stored as they compare: byte `Cow`s as bytes.
                let key = self.byte_value(second()?)?;
                if op == Builtin::SetContains {
                    return Ok(Kind::Method(Box::new(set), "includes", vec![key]));
                }
                Ok(set_insert(set, key, call.hir_id.local_id.as_u32()))
            }
            Builtin::SetFromIter => self.set_from_iter(first, call),
            Builtin::SetUnion | Builtin::SetIntersection => {
                let (a, b) = (self.expr(first)?, self.expr(second()?)?);
                let tag = call.hir_id.local_id.as_u32();
                let (na, nb, x) = (
                    format!("__port_set_{tag}"),
                    format!("__port_other_{tag}"),
                    format!("__port_item_{tag}"),
                );
                let set_ty = a.ty.clone();
                let Type::Array(element) = set_ty.clone() else {
                    return Err(unsupported());
                };
                let contains = |set: &str| Expr {
                    ty: Type::Bool,
                    kind: Kind::Method(
                        Box::new(local(set, set_ty.clone())),
                        "includes",
                        vec![local(&x, (*element).clone())],
                    ),
                };
                let keep = |inside: Expr| Expr {
                    ty: Type::Function(vec![(*element).clone()], Box::new(Type::Bool)),
                    kind: Kind::Lambda(vec![x.clone()], vec![Stmt::Return(inside)]),
                };
                let tail = if op == Builtin::SetIntersection {
                    Kind::Method(Box::new(local(&na, set_ty.clone())), "filter", vec![keep(contains(&nb))])
                } else {
                    let rest = Expr {
                        ty: set_ty.clone(),
                        kind: Kind::Method(
                            Box::new(local(&nb, set_ty.clone())),
                            "filter",
                            vec![keep(Expr {
                                ty: Type::Bool,
                                kind: Kind::Not(Box::new(contains(&na))),
                            })],
                        ),
                    };
                    Kind::Method(Box::new(local(&na, set_ty.clone())), "concat", vec![rest])
                };
                Ok(Kind::Block(
                    vec![Stmt::Let(na.clone(), a), Stmt::Let(nb.clone(), b)],
                    Box::new(Expr { ty: set_ty, kind: tail }),
                ))
            }
            Builtin::Windows => self.windows(first, second()?, call),
            Builtin::OsToText => self.os_to_text(first, call, result),
            Builtin::OsLossy => {
                let bytes = self.expr(first)?;
                if bytes.ty != Type::Bytes {
                    return Err(unsupported());
                }
                Ok(lossy_text(bytes).kind)
            }
            Builtin::TryFrom => self.try_from(first, call).and_then(|k| k.ok_or_else(unsupported)),
            Builtin::MutexLock => {
                let ok = self
                    .tcx
                    .lang_items()
                    .get(LangItem::ResultOk)
                    .ok_or_else(unsupported)?;
                let class = self.class(
                    self.types.expr_ty(call),
                    hir::def::Res::Def(DefKind::Variant, ok),
                    span,
                )?;
                Ok(Kind::Construct(
                    class,
                    vec![("item0".into(), self.expr(first)?)],
                ))
            }
            // Ported paths are Unix paths.
            Builtin::IsSeparator => Ok(Kind::Binary(
                "==",
                child(first)?,
                Box::new(Expr {
                    ty: Type::Char,
                    kind: Kind::String("/".into()),
                }),
            )),
            Builtin::VecClear => Ok(Kind::Method(child(first)?, "clear", vec![])),
            Builtin::VecPop => {
                let items = self.expr(first)?;
                let Some((class, payload)) = self.some_payload(result) else {
                    return Ok(Kind::Method(Box::new(items), "pop", vec![]));
                };
                // A nullable element needs the length to tell `Some(None)` apart.
                let tag = call.hir_id.local_id.as_u32();
                let (held, had) = (format!("__port_items_{tag}"), format!("__port_had_{tag}"));
                let items_ty = items.ty.clone();
                let nonempty = Expr {
                    ty: Type::Bool,
                    kind: Kind::Binary(
                        ">",
                        Box::new(Expr {
                            ty: Type::Int,
                            kind: Kind::Length(Box::new(local(&held, items_ty.clone()))),
                        }),
                        Box::new(Expr {
                            ty: Type::Int,
                            kind: Kind::Integer(0),
                        }),
                    ),
                };
                let popped = Expr {
                    ty: payload.clone(),
                    kind: Kind::Method(Box::new(local(&held, items_ty)), "pop", vec![]),
                };
                let fields = if payload == Type::Unit {
                    vec![]
                } else {
                    vec![("value".into(), popped)]
                };
                let some = Expr {
                    ty: Type::Named(class.clone()),
                    kind: Kind::Construct(class, fields),
                };
                let none = Expr {
                    ty: result.clone(),
                    kind: Kind::Null,
                };
                Ok(Kind::Block(
                    vec![Stmt::Let(held, items), Stmt::Let(had.clone(), nonempty)],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: Kind::Select(
                            Box::new(local(&had, Type::Bool)),
                            Box::new(some),
                            Box::new(none),
                        ),
                    }),
                ))
            }
            // Borrowing (dynamic borrow checking aside) hands out the cell.
            Builtin::CellBorrow => Ok(self.expr(first)?.kind),
            Builtin::CellGet => Ok(Kind::Field(child(first)?, "value".into())),
            // Membership under the element type's `PartialEq`.
            Builtin::SliceContains => {
                let sequence = self
                    .specialize(self.types.expr_ty_adjusted(first), span)?
                    .peel_refs();
                let item = match sequence.kind() {
                    rustc_middle::ty::Slice(item) | rustc_middle::ty::Array(item, _) => *item,
                    _ => return Err(unsupported()),
                };
                let items = self.expr(first)?;
                let element = match &items.ty {
                    Type::Array(element) => (**element).clone(),
                    Type::Bytes | Type::IntVec => Type::Int,
                    _ => return Err(unsupported()),
                };
                let needle = self.expr(second()?)?;
                let tag = call.hir_id.local_id.as_u32();
                let (name, each) = (format!("__port_needle_{tag}"), format!("__port_each_{tag}"));
                let same = self
                    .value_eq(item, local(&each, element.clone()), local(&name, needle.ty.clone()), span)?
                    .ok_or_else(unsupported)?;
                Ok(Kind::Block(
                    vec![Stmt::Let(name, needle)],
                    Box::new(Expr {
                        ty: Type::Bool,
                        kind: Kind::Method(
                            Box::new(items),
                            "some",
                            vec![Expr {
                                ty: Type::Function(vec![element], Box::new(Type::Bool)),
                                kind: Kind::Lambda(vec![each], vec![Stmt::Return(same)]),
                            }],
                        ),
                    }),
                ))
            }
            Builtin::CellGetMut => {
                let cell = self.expr(first)?;
                Ok(if cell.ty == *result {
                    cell.kind
                } else {
                    Kind::Field(Box::new(cell), "value".into())
                })
            }
            Builtin::AtomicFetchAdd | Builtin::AtomicFetchSub | Builtin::AtomicCompareExchange => {
                self.atomic_update(first, op, rest, result, call)
            }
            Builtin::CellReplace => {
                let cell = self.expr(first)?;
                let tag = call.hir_id.local_id.as_u32();
                let (held, old) = (format!("__port_cell_{tag}"), format!("__port_old_{tag}"));
                let cell_ty = cell.ty.clone();
                let value = |held: &str| Expr {
                    ty: result.clone(),
                    kind: Kind::Field(
                        Box::new(Expr {
                            ty: cell_ty.clone(),
                            kind: Kind::Local(held.into()),
                        }),
                        "value".into(),
                    ),
                };
                Ok(Kind::Block(
                    vec![
                        Stmt::Let(held.clone(), cell),
                        Stmt::Let(old.clone(), value(&held)),
                        Stmt::Assign(value(&held), self.expr(second()?)?),
                    ],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: Kind::Local(old),
                    }),
                ))
            }
        }
    }
}

#[derive(Default)]
pub struct Builtins {
    pub types: HashMap<DefId, Adt>,
    pub constants: HashMap<DefId, Constant>,
    pub calls: HashMap<DefId, Builtin>,
    /// `fmt::Display::fmt`, which user types implement.
    pub display_fmt: Option<DefId>,
    pub from: Option<DefId>,
}

/// `anyhow`'s error type, its constructors and the macro internals they
/// expand to. Its type-erased representation has no BAML equivalent.
fn register_anyhow(tcx: TyCtxt<'_>, root: DefId, ids: &mut Builtins) {
    let error = export(tcx, root, Symbol::intern("Error"), DefKind::Struct);
    let Some(error) = error else {
        return;
    };
    ids.types.insert(error, Adt::AnyhowError);
    for &imp in tcx.inherent_impls(error) {
        for method in ["msg", "new"] {
            if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                ids.calls.insert(id, Builtin::AnyhowMsg);
            }
        }
    }
    if let Some(context) = export(tcx, root, Symbol::intern("Context"), DefKind::Trait) {
        for (method, op) in [
            ("context", Builtin::AnyhowContext),
            ("with_context", Builtin::AnyhowWithContext),
        ] {
            if let Some(id) = associated(tcx, context, Symbol::intern(method)) {
                ids.calls.insert(id, op);
            }
            // Context's impls carry their own items, which calls resolve to.
            for imp in tcx.all_impls(context) {
                if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                    ids.calls.insert(id, op);
                }
            }
        }
    }
    let Some(private) = export(tcx, root, Symbol::intern("__private"), DefKind::Mod) else {
        return;
    };
    for (name, op) in [
        ("format_err", Builtin::AnyhowFormatErr),
        ("must_use", Builtin::MustUse),
    ] {
        if let Some(id) = export(tcx, private, Symbol::intern(name), DefKind::Fn) {
            ids.calls.insert(id, op);
        }
    }
    let Some(kind) = export(tcx, private, Symbol::intern("kind"), DefKind::Mod) else {
        return;
    };
    for name in ["AdhocKind", "TraitKind", "BoxedKind"] {
        let Some(id) = export(tcx, kind, Symbol::intern(name), DefKind::Trait)
            .and_then(|t| associated(tcx, t, Symbol::intern("anyhow_kind")))
        else {
            continue;
        };
        ids.calls.insert(id, Builtin::Identity);
        let output = tcx.fn_sig(id).skip_binder().skip_binder().output();
        if let rustc_middle::ty::Adt(def, _) = output.kind() {
            for &imp in tcx.inherent_impls(def.did()) {
                if let Some(id) = associated(tcx, imp, Symbol::intern("new")) {
                    ids.calls.insert(id, Builtin::AnyhowKindNew);
                }
            }
        }
    }
}

// Only look up names within an already resolved module or impl. This also
// handles stdarch exports whose implementation lives in core_arch::arm_shared.
fn export(tcx: TyCtxt<'_>, module: DefId, name: Symbol, kind: DefKind) -> Option<DefId> {
    // Replays of a dependency resolve its own exports in the local crate.
    let children = match module.as_local() {
        Some(local) => tcx.module_children_local(local),
        None => tcx.module_children(module),
    };
    children.iter().find_map(|child| {
        let id = child.res.opt_def_id()?;
        (child.ident.name == name && tcx.def_kind(id) == kind).then_some(id)
    })
}

fn associated(tcx: TyCtxt<'_>, owner: DefId, name: Symbol) -> Option<DefId> {
    tcx.associated_items(owner)
        .in_definition_order()
        .find(|item| item.opt_name() == Some(name))
        .map(|item| item.def_id)
}

/// The class `std::num::ParseIntError` lowers to.
pub(super) const PARSE_INT_ERROR: &str = "__port_parse_int_error";

fn arithmetic(op: &'static str, a: Expr, b: Expr) -> Expr {
    Expr {
        ty: Type::Int,
        kind: Kind::Binary(op, Box::new(a), Box::new(b)),
    }
}

fn condition(op: &'static str, a: Expr, b: Expr) -> Expr {
    Expr {
        ty: Type::Bool,
        kind: Kind::Binary(op, Box::new(a), Box::new(b)),
    }
}

fn select(test: Expr, yes: Expr, no: Expr) -> Expr {
    Expr {
        ty: yes.ty.clone(),
        kind: Kind::Select(Box::new(test), Box::new(yes), Box::new(no)),
    }
}

/// The inclusive bounds of an integer type of `bits` width, or `None` for
/// `u64`, whose maximum BAML's 64-bit signed integers cannot hold.
fn int_bounds(bits: u64, signed: bool) -> Option<(i64, i64)> {
    match (bits, signed) {
        (64, true) => Some((i64::MIN, i64::MAX)),
        (64, false) => None,
        (bits, true) => Some((-(1 << (bits - 1)), (1 << (bits - 1)) - 1)),
        (bits, false) => Some((0, (1 << bits) - 1)),
    }
}

/// `IntoIterator` for owned vectors, arrays and options, and the iterators
/// it returns; see `Adt::Cursor`.
fn register_cursors(tcx: TyCtxt<'_>, ids: &mut Builtins) {
    let lang = tcx.lang_items();
    let Some(into_iter) = lang.get(LangItem::IntoIterIntoIter) else {
        return;
    };
    let impls = tcx.trait_impls_of(tcx.parent(into_iter)).non_blanket_impls();
    let owners = [
        lang.option_type().map(SimplifiedType::Adt),
        tcx.get_diagnostic_item(sym::Vec).map(SimplifiedType::Adt),
        Some(SimplifiedType::Array),
    ];
    for owner in owners.into_iter().flatten() {
        for &imp in impls.get(&owner).into_iter().flatten() {
            let (Some(method), Some(assoc)) = (
                associated(tcx, imp, sym::into_iter),
                associated(tcx, imp, Symbol::intern("IntoIter")),
            ) else {
                continue;
            };
            let rustc_middle::ty::Adt(def, _) = tcx.type_of(assoc).skip_binder().kind() else {
                continue;
            };
            let iterator = def.did();
            ids.calls.insert(method, Builtin::IntoCursor);
            ids.types.insert(iterator, Adt::Cursor);
            for (owner, name, op) in [
                (lang.iterator_trait(), "next", Builtin::PeekableNext),
                (lang.clone_trait(), "clone", Builtin::PeekableClone),
            ] {
                let Some(owner) = owner else { continue };
                let impls = tcx.trait_impls_of(owner).non_blanket_impls();
                for &imp in impls
                    .get(&SimplifiedType::Adt(iterator))
                    .into_iter()
                    .flatten()
                {
                    if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                        ids.calls.insert(id, op);
                    }
                }
            }
            for &imp in tcx.inherent_impls(iterator) {
                if let Some(id) = associated(tcx, imp, Symbol::intern("as_slice")) {
                    ids.calls.insert(id, Builtin::CursorRest);
                }
            }
        }
    }
}

fn register_sets(tcx: TyCtxt<'_>, ids: &mut Builtins) {
    let Some(set) = tcx.get_diagnostic_item(Symbol::intern("BTreeSet")) else {
        return;
    };
    ids.types.insert(set, Adt::Set);
    for &imp in tcx.inherent_impls(set) {
        for (name, op) in [
            ("new", Builtin::SetNew),
            ("insert", Builtin::SetInsert),
            ("contains", Builtin::SetContains),
            ("len", Builtin::SliceLen),
            ("is_empty", Builtin::SliceEmpty),
            ("union", Builtin::SetUnion),
            ("intersection", Builtin::SetIntersection),
        ] {
            let Some(id) = associated(tcx, imp, Symbol::intern(name)) else {
                continue;
            };
            ids.calls.insert(id, op);
            if matches!(op, Builtin::SetUnion | Builtin::SetIntersection)
                && let rustc_middle::ty::Adt(def, _) =
                    tcx.fn_sig(id).skip_binder().skip_binder().output().kind()
            {
                ids.types.insert(def.did(), Adt::SetView);
            }
        }
    }
    if let Some(from_iter) = tcx.get_diagnostic_item(sym::FromIterator) {
        let impls = tcx.trait_impls_of(from_iter).non_blanket_impls();
        for &imp in impls.get(&SimplifiedType::Adt(set)).into_iter().flatten() {
            if let Some(id) = associated(tcx, imp, Symbol::intern("from_iter")) {
                ids.calls.insert(id, Builtin::SetFromIter);
            }
        }
    }
    for &imp in tcx.incoherent_impls(SimplifiedType::Slice) {
        if let Some(id) = associated(tcx, imp, Symbol::intern("windows")) {
            ids.calls.insert(id, Builtin::Windows);
            if let rustc_middle::ty::Adt(def, _) =
                tcx.fn_sig(id).skip_binder().skip_binder().output().kind()
            {
                ids.types.insert(def.did(), Adt::Windows);
            }
        }
    }
}

/// The class `std::io::Error` lowers to.
pub(super) const IO_ERROR: &str = "__port_io_error";

pub(super) fn io_error(kind: Expr, message: Expr) -> Kind {
    Kind::Construct(
        IO_ERROR.into(),
        vec![("kind".into(), kind), ("message".into(), message)],
    )
}

/// The class `anyhow::Error` lowers to.
pub(super) const ANYHOW_ERROR: &str = "__port_anyhow_error";

pub(super) fn anyhow_error(message: Expr, causes: Vec<Expr>) -> Kind {
    Kind::Construct(
        ANYHOW_ERROR.into(),
        vec![
            ("message".into(), message),
            (
                "causes".into(),
                Expr {
                    ty: Type::Array(Box::new(Type::String)),
                    kind: Kind::Array(causes),
                },
            ),
        ],
    )
}

/// A value no holder can mutate, so a copy of it is a clone.
pub(crate) fn immutable_value(t: &Type) -> bool {
    match t {
        Type::String | Type::Int | Type::Byte | Type::Float | Type::Bool => true,
        Type::Optional(inner) => immutable_value(inner),
        _ => false,
    }
}

impl Builtins {
    pub fn new(tcx: TyCtxt<'_>) -> Self {
        let mut ids = Self::default();
        let lang = tcx.lang_items();
        for (id, kind) in [
            (lang.option_type(), Adt::Option),
            (tcx.get_diagnostic_item(sym::Result), Adt::Result),
            (tcx.get_diagnostic_item(sym::Vec), Adt::Vec),
            (tcx.get_diagnostic_item(sym::String), Adt::String),
            (lang.owned_box(), Adt::Box),
            (tcx.get_diagnostic_item(sym::Cell), Adt::Cell),
            (tcx.get_diagnostic_item(sym::RefCell), Adt::Cell),
            (tcx.get_diagnostic_item(sym::Arc), Adt::Shared),
            (tcx.get_diagnostic_item(sym::Rc), Adt::Shared),
        ] {
            if let Some(id) = id {
                ids.types.insert(id, kind);
            }
        }
        for (symbol, op) in [
            (sym::mem_swap, Builtin::Swap),
            (sym::cmp_ord_min, Builtin::Min),
            (sym::cmp_ord_max, Builtin::Max),
            (sym::iterator_collect_fn, Builtin::Collect),
            (sym::str_from_utf8, Builtin::FromUtf8),
            (Symbol::intern("cmp_min"), Builtin::Min),
            (Symbol::intern("cmp_max"), Builtin::Max),
            (Symbol::intern("vec_from_elem"), Builtin::FromElem),
            (Symbol::intern("vec_new"), Builtin::VecNew),
            (
                Symbol::intern("box_assume_init_into_vec_unsafe"),
                Builtin::VecLiteral,
            ),
            (Symbol::intern("string_from_utf8"), Builtin::StringFromUtf8),
            (Symbol::intern("enumerate_method"), Builtin::Enumerate),
            (Symbol::intern("iter_cloned"), Builtin::IterCloned),
            (Symbol::intern("iter_copied"), Builtin::IterCloned),
            (Symbol::intern("str_chars"), Builtin::Chars),
            (Symbol::intern("str_len"), Builtin::StrLen),
        ] {
            if let Some(id) = tcx.get_diagnostic_item(symbol) {
                ids.calls.insert(id, op);
            }
        }
        if let Some(nonzero) = tcx.get_diagnostic_item(Symbol::intern("NonZero")) {
            ids.types.insert(nonzero, Adt::NonZero);
            for &imp in tcx.inherent_impls(nonzero) {
                for (name, op) in [
                    ("new", Builtin::NonZeroNew),
                    ("new_unchecked", Builtin::Identity),
                    ("get", Builtin::Identity),
                ] {
                    if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                        ids.calls.insert(id, op);
                    }
                }
            }
        }
        for int in [
            SimplifiedType::Uint(rustc_middle::ty::UintTy::U8),
            SimplifiedType::Uint(rustc_middle::ty::UintTy::U16),
            SimplifiedType::Uint(rustc_middle::ty::UintTy::U32),
            SimplifiedType::Uint(rustc_middle::ty::UintTy::U64),
            SimplifiedType::Uint(rustc_middle::ty::UintTy::Usize),
            SimplifiedType::Int(rustc_middle::ty::IntTy::I8),
            SimplifiedType::Int(rustc_middle::ty::IntTy::I16),
            SimplifiedType::Int(rustc_middle::ty::IntTy::I32),
            SimplifiedType::Int(rustc_middle::ty::IntTy::I64),
            SimplifiedType::Int(rustc_middle::ty::IntTy::Isize),
        ] {
            for &imp in tcx.incoherent_impls(int) {
                for (name, op) in [
                    ("wrapping_add", Builtin::WrappingAdd),
                    ("wrapping_sub", Builtin::WrappingSub),
                    ("wrapping_mul", Builtin::WrappingMul),
                    ("checked_add", Builtin::Checked("+")),
                    ("checked_sub", Builtin::Checked("-")),
                    ("checked_mul", Builtin::Checked("*")),
                ] {
                    if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                        ids.calls.insert(id, op);
                    }
                }
            }
        }
        for (name, kind) in [
            ("HashMap", Adt::Map),
            ("hashmap_keys_ty", Adt::MapKeys),
            ("hashmap_values_ty", Adt::MapValues),
            ("hashmap_iter_ty", Adt::MapEntries),
        ] {
            if let Some(id) = tcx.get_diagnostic_item(Symbol::intern(name)) {
                ids.types.insert(id, kind);
            }
        }
        for (owner, methods) in [
            (
                "HashMap",
                &[
                    ("new", Builtin::MapNew),
                    ("with_capacity", Builtin::MapNew),
                    ("insert", Builtin::MapInsert),
                    ("get", Builtin::MapGet),
                    ("contains_key", Builtin::MapContains),
                    ("remove", Builtin::MapRemove),
                    ("len", Builtin::MapLen),
                    ("is_empty", Builtin::MapIsEmpty),
                    ("keys", Builtin::MapKeys),
                    ("values", Builtin::MapValues),
                    ("iter", Builtin::MapEntries),
                    ("entry", Builtin::MapEntry),
                ][..],
            ),
            (
                "HashMapEntry",
                &[
                    ("or_insert", Builtin::EntryOrInsert),
                    ("or_insert_with", Builtin::EntryOrInsertWith),
                    ("or_default", Builtin::EntryOrDefault),
                ][..],
            ),
        ] {
            let Some(owner) = tcx.get_diagnostic_item(Symbol::intern(owner)) else {
                continue;
            };
            for &imp in tcx.inherent_impls(owner) {
                for &(name, op) in methods {
                    if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                        ids.calls.insert(id, op);
                    }
                }
            }
        }
        if let Some(peekable) = tcx.get_diagnostic_item(Symbol::intern("IterPeekable")) {
            ids.types.insert(peekable, Adt::Peekable);
            for &imp in tcx.inherent_impls(peekable) {
                if let Some(id) = associated(tcx, imp, Symbol::intern("peek")) {
                    ids.calls.insert(id, Builtin::PeekablePeek);
                }
            }
            for (owner, name, op) in [
                (lang.iterator_trait(), "next", Builtin::PeekableNext),
                (lang.clone_trait(), "clone", Builtin::PeekableClone),
            ] {
                let Some(owner) = owner else { continue };
                let impls = tcx.trait_impls_of(owner).non_blanket_impls();
                for &imp in impls
                    .get(&SimplifiedType::Adt(peekable))
                    .into_iter()
                    .flatten()
                {
                    if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                        ids.calls.insert(id, op);
                    }
                }
            }
        }
        if let Some(id) = tcx.get_diagnostic_item(Symbol::intern("SliceIter")) {
            ids.types.insert(id, Adt::SliceIter);
        }
        if let Some(id) = tcx.get_diagnostic_item(Symbol::intern("slice_iter")) {
            ids.calls.insert(id, Builtin::Identity);
        }
        if let Some(rev) = lang
            .iterator_trait()
            .and_then(|t| associated(tcx, t, Symbol::intern("rev")))
        {
            ids.calls.insert(rev, Builtin::Reverse);
            if let rustc_middle::ty::Adt(def, _) =
                tcx.fn_sig(rev).skip_binder().skip_binder().output().kind()
            {
                ids.types.insert(def.did(), Adt::Rev);
            }
        }
        if let Some(take_while) = lang
            .iterator_trait()
            .and_then(|t| associated(tcx, t, Symbol::intern("take_while")))
        {
            ids.calls.insert(take_while, Builtin::TakeWhile);
            if let rustc_middle::ty::Adt(def, _) =
                tcx.fn_sig(take_while).skip_binder().skip_binder().output().kind()
            {
                ids.types.insert(def.did(), Adt::TakeWhile);
            }
        }
        if let Some(map) = lang
            .iterator_trait()
            .and_then(|t| associated(tcx, t, sym::map))
            && let rustc_middle::ty::Adt(def, _) =
                tcx.fn_sig(map).skip_binder().skip_binder().output().kind()
        {
            ids.types.insert(def.did(), Adt::MapIter);
        }
        register_cursors(tcx, &mut ids);
        register_sets(tcx, &mut ids);
        if let Some(id) = lang.get(LangItem::SliceLen) {
            ids.calls.insert(id, Builtin::SliceLen);
        }
        for (owner, symbol, op) in [
            (
                tcx.get_diagnostic_item(sym::AsRef),
                Symbol::intern("as_ref"),
                Builtin::AsRef,
            ),
            (lang.iterator_trait(), sym::count, Builtin::Count),
            (lang.clone_trait(), sym::clone, Builtin::CloneValue),
            (lang.iterator_trait(), Symbol::intern("any"), Builtin::Any),
            (lang.iterator_trait(), Symbol::intern("all"), Builtin::All),
            (lang.iterator_trait(), sym::map, Builtin::IterMap),
            (
                lang.iterator_trait(),
                Symbol::intern("peekable"),
                Builtin::Peekable,
            ),
            (lang.from_trait(), sym::from, Builtin::From),
            (
                tcx.get_diagnostic_item(sym::TryFrom),
                Symbol::intern("try_from"),
                Builtin::TryFrom,
            ),
            (
                tcx.get_diagnostic_item(sym::Into),
                Symbol::intern("into"),
                Builtin::Into,
            ),
        ] {
            if let Some(id) = owner.and_then(|id| associated(tcx, id, symbol)) {
                ids.calls.insert(id, op);
                if op == Builtin::From {
                    ids.from = Some(id);
                }
            }
        }
        for (owner, name, op) in [
            (
                tcx.get_diagnostic_item(sym::Result),
                "unwrap_err",
                Builtin::UnwrapErr,
            ),
            (tcx.get_diagnostic_item(sym::Result), "is_ok", Builtin::IsOk),
            (
                tcx.get_diagnostic_item(sym::Result),
                "is_err",
                Builtin::IsErr,
            ),
            (lang.option_type(), "unwrap_or", Builtin::UnwrapOr),
            (lang.option_type(), "is_some", Builtin::OptionIsSome),
            (lang.option_type(), "is_none", Builtin::OptionIsNone),
            (lang.option_type(), "unwrap", Builtin::OptionUnwrap),
            (lang.option_type(), "expect", Builtin::OptionExpect),
            (
                lang.option_type(),
                "unwrap_or_default",
                Builtin::OptionUnwrapOrDefault,
            ),
            // Borrows are erased and copies of immutable values are shared.
            (lang.option_type(), "as_ref", Builtin::Identity),
            (lang.option_type(), "as_deref", Builtin::Identity),
            (lang.option_type(), "copied", Builtin::Identity),
            (lang.option_type(), "is_some_and", Builtin::IsSomeAnd),
            (lang.option_type(), "ok_or", Builtin::OptionOkOr),
            (lang.option_type(), "ok_or_else", Builtin::OptionOkOrElse),
            (lang.option_type(), "map_or", Builtin::MapOr),
            (lang.option_type(), "map", Builtin::Map),
            (
                tcx.get_diagnostic_item(sym::Result),
                "map",
                Builtin::ResultMap,
            ),
            (
                tcx.get_diagnostic_item(sym::Result),
                "map_err",
                Builtin::ResultMapErr,
            ),
            (
                tcx.get_diagnostic_item(sym::Result),
                "unwrap_or",
                Builtin::ResultUnwrapOr,
            ),
            (
                tcx.get_diagnostic_item(sym::Result),
                "unwrap_or_else",
                Builtin::ResultUnwrapOrElse,
            ),
            (
                tcx.get_diagnostic_item(sym::Result),
                "ok",
                Builtin::ResultOk,
            ),
            (
                tcx.get_diagnostic_item(sym::Result),
                "unwrap",
                Builtin::Unwrap,
            ),
            (tcx.get_diagnostic_item(sym::Vec), "push", Builtin::Push),
            (tcx.get_diagnostic_item(sym::Vec), "extend_from_slice", Builtin::Extend),
            (tcx.get_diagnostic_item(sym::Vec), "pop", Builtin::VecPop),
            (
                tcx.get_diagnostic_item(sym::Vec),
                "with_capacity",
                Builtin::WithCapacity,
            ),
            (
                tcx.get_diagnostic_item(sym::Vec),
                "clear",
                Builtin::VecClear,
            ),
            (tcx.get_diagnostic_item(sym::Vec), "len", Builtin::SliceLen),
            (
                tcx.get_diagnostic_item(sym::Vec),
                "is_empty",
                Builtin::SliceEmpty,
            ),
            (
                tcx.get_diagnostic_item(sym::Result),
                "expect",
                Builtin::Expect,
            ),
        ] {
            if let Some(owner) = owner {
                for &imp in tcx.inherent_impls(owner) {
                    if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                        ids.calls.insert(id, op);
                    }
                }
            }
        }
        for (primitive, name, method) in [
            (SimplifiedType::Str, "starts_with", "starts_with"),
            (SimplifiedType::Str, "ends_with", "ends_with"),
            (SimplifiedType::Str, "contains", "includes"),
            (SimplifiedType::Str, "repeat", "repeat"),
            (SimplifiedType::Str, "trim", "trim"),
            (SimplifiedType::Str, "lines", "lines"),
            (SimplifiedType::Str, "trim_start", "trim_start"),
            (SimplifiedType::Str, "trim_end", "trim_end"),
            (SimplifiedType::Str, "to_lowercase", "to_lower_case"),
            (SimplifiedType::Str, "to_uppercase", "to_upper_case"),
            (SimplifiedType::Char, "is_ascii_digit", "is_ascii_numeric"),
            (SimplifiedType::Char, "is_ascii_alphabetic", "is_ascii_alphabetic"),
            (SimplifiedType::Char, "is_ascii_alphanumeric", "is_ascii_alphanumeric"),
            (SimplifiedType::Char, "is_ascii_uppercase", "is_ascii_uppercase"),
            (SimplifiedType::Char, "is_ascii_lowercase", "is_ascii_lowercase"),
            (SimplifiedType::Char, "is_ascii_whitespace", "is_ascii_whitespace"),
            (SimplifiedType::Char, "is_ascii_hexdigit", "is_ascii_hex"),
            (SimplifiedType::Char, "is_ascii", "is_ascii"),
            // BAML's Unicode classes test every character; one char agrees
            // with Rust's `char` methods.
            (SimplifiedType::Char, "is_alphabetic", "is_alphabetic"),
            (SimplifiedType::Char, "is_numeric", "is_numeric"),
            (SimplifiedType::Char, "is_alphanumeric", "is_alphanumeric"),
            (SimplifiedType::Char, "is_uppercase", "is_uppercase"),
            (SimplifiedType::Char, "is_lowercase", "is_lowercase"),
            (SimplifiedType::Char, "is_whitespace", "is_whitespace"),
            (SimplifiedType::Char, "is_control", "is_control"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_digit", "is_ascii_numeric"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_alphabetic", "is_ascii_alphabetic"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_alphanumeric", "is_ascii_alphanumeric"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_uppercase", "is_ascii_uppercase"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_lowercase", "is_ascii_lowercase"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_whitespace", "is_ascii_whitespace"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii_hexdigit", "is_ascii_hex"),
            (SimplifiedType::Uint(rustc_middle::ty::UintTy::U8), "is_ascii", "is_ascii"),
        ] {
            for &imp in tcx.incoherent_impls(primitive) {
                if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                    ids.calls.insert(id, Builtin::TextMethod(method));
                }
            }
        }
        for (primitive, name, op) in [
            (SimplifiedType::Slice, "reverse", Builtin::SliceReverse),
            (SimplifiedType::Slice, "starts_with", Builtin::StartsWith),
            (SimplifiedType::Slice, "strip_prefix", Builtin::StripPrefix),
            (SimplifiedType::Slice, "first", Builtin::First),
            (SimplifiedType::Slice, "last", Builtin::Last),
            (SimplifiedType::Slice, "first_mut", Builtin::FirstMut),
            (SimplifiedType::Slice, "last_mut", Builtin::LastMut),
            (SimplifiedType::Slice, "join", Builtin::Join),
            (SimplifiedType::Slice, "to_vec", Builtin::SliceToVec),
            (SimplifiedType::Slice, "contains", Builtin::SliceContains),
            (SimplifiedType::Slice, "iter_mut", Builtin::SliceIterMut),
            (SimplifiedType::Slice, "sort", Builtin::SliceSort),
            (SimplifiedType::Slice, "sort_unstable", Builtin::SliceSort),
            (SimplifiedType::Str, "is_empty", Builtin::StrEmpty),
            (SimplifiedType::Str, "as_bytes", Builtin::StrBytes),
            (SimplifiedType::Str, "parse", Builtin::Parse),
            (SimplifiedType::Str, "split_at", Builtin::StrSplitAt),
            (SimplifiedType::Slice, "get", Builtin::SliceGet),
            (SimplifiedType::Slice, "is_empty", Builtin::SliceEmpty),
            (SimplifiedType::Slice, "sort_by_key", Builtin::SortByKey),
            (
                SimplifiedType::Slice,
                "binary_search_by_key",
                Builtin::BinarySearchByKey,
            ),
            (SimplifiedType::Slice, "as_ptr", Builtin::SlicePtr),
            (SimplifiedType::Float(FloatTy::F64), "abs", Builtin::Abs),
        ] {
            for &imp in tcx.incoherent_impls(primitive) {
                if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                    ids.calls.insert(id, op);
                }
            }
        }
        for &imp in tcx.incoherent_impls(SimplifiedType::Char) {
            if let Some(id) = associated(tcx, imp, Symbol::intern("MAX")) {
                ids.constants.insert(id, Constant::CharMax);
            }
        }
        for krate in tcx.crates(()).iter().copied().chain([LOCAL_CRATE]) {
            if tcx.crate_name(krate).as_str() == "anyhow" {
                register_anyhow(tcx, krate.as_def_id(), &mut ids);
            }
            if tcx.crate_name(krate).as_str() != "regex_automata" {
                continue;
            }
            let pool = export(tcx, krate.as_def_id(), Symbol::intern("util"), DefKind::Mod)
                .and_then(|m| export(tcx, m, Symbol::intern("pool"), DefKind::Mod));
            for (item, kind, methods) in [
                (
                    "Pool",
                    Adt::Pool,
                    &[
                        ("new", Builtin::PoolNew),
                        ("with_capacity", Builtin::PoolNew),
                        ("with_available_parallelism_capacity", Builtin::PoolNew),
                        ("get", Builtin::PoolGet),
                    ][..],
                ),
                ("PoolGuard", Adt::PoolGuard, &[("put", Builtin::PoolPut)][..]),
            ] {
                let Some(id) = pool.and_then(|m| export(tcx, m, Symbol::intern(item), DefKind::Struct))
                else {
                    continue;
                };
                ids.types.insert(id, kind);
                for &imp in tcx.inherent_impls(id) {
                    for &(method, op) in methods {
                        if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                            ids.calls.insert(id, op);
                        }
                    }
                }
            }
        }
        for &krate in tcx.crates(()) {
            let root = krate.as_def_id();
            let name = tcx.crate_name(krate);
            if name == Symbol::intern("bstr")
                && crate::wrapper::registered_bstr(tcx.stable_crate_id(krate).as_u64())
            {
                if let Some(id) = export(tcx, root, Symbol::intern("B"), DefKind::Fn) {
                    ids.calls.insert(id, Builtin::BorrowBytes);
                }
                for (owner, method, op) in [
                    ("ByteVec", "from_slice", Builtin::CopyBytes),
                    ("ByteSlice", "escape_bytes", Builtin::Escape),
                    ("ByteVec", "unescape_bytes", Builtin::Unescape),
                    ("ByteVec", "into_string", Builtin::StringFromUtf8),
                ] {
                    if let Some(id) = export(tcx, root, Symbol::intern(owner), DefKind::Trait)
                        .and_then(|t| associated(tcx, t, Symbol::intern(method)))
                    {
                        ids.calls.insert(id, op);
                    }
                }
            }
            if !matches!(name, sym::std | sym::core | sym::alloc) {
                continue;
            }
            let module = |s| export(tcx, root, Symbol::intern(s), DefKind::Mod);
            if name == sym::std
                && let Some(io) = module("io")
            {
                if let Some(error) = export(tcx, io, Symbol::intern("Error"), DefKind::Struct) {
                    ids.types.insert(error, Adt::IoError);
                    // The struct and its methods can live in different crates.
                    for &imp in tcx
                        .inherent_impls(error)
                        .iter()
                        .chain(tcx.incoherent_impls(SimplifiedType::Adt(error)))
                    {
                        for (method, op) in [
                            ("new", Builtin::IoErrorNew),
                            ("other", Builtin::IoErrorOther),
                            ("kind", Builtin::IoErrorKind),
                        ] {
                            if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                ids.calls.insert(id, op);
                            }
                        }
                    }
                }
                for (name, op) in [("_print", Builtin::Print), ("_eprint", Builtin::EPrint)] {
                    if let Some(id) = export(tcx, io, Symbol::intern(name), DefKind::Fn) {
                        ids.calls.insert(id, op);
                    }
                }
                if let Some(fmt) = module("fmt") {
                    if let Some(formatter) =
                        export(tcx, fmt, Symbol::intern("Formatter"), DefKind::Struct)
                    {
                        ids.types.insert(formatter, Adt::Formatter);
                        for &imp in tcx.inherent_impls(formatter) {
                            for (method, op) in [
                                ("write_str", Builtin::FormatterWriteStr),
                                ("write_fmt", Builtin::FormatterWriteFmt),
                            ] {
                                if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                    ids.calls.insert(id, op);
                                }
                            }
                        }
                    }
                    if let Some(error) = export(tcx, fmt, Symbol::intern("Error"), DefKind::Struct) {
                        ids.types.insert(error, Adt::FmtError);
                    }
                }
                for (parent, item) in [("num", "TryFromIntError"), ("char", "TryFromCharError")] {
                    if let Some(id) = module(parent)
                        .and_then(|m| export(tcx, m, Symbol::intern(item), DefKind::Struct))
                    {
                        ids.types.insert(id, Adt::TryFromError);
                    }
                }
                if let Some(fmt) = module("fmt") {
                    if let Some(id) = export(tcx, fmt, Symbol::intern("Display"), DefKind::Trait)
                        .and_then(|t| associated(tcx, t, Symbol::intern("fmt")))
                    {
                        ids.calls.insert(id, Builtin::DisplayFmt);
                        ids.display_fmt = Some(id);
                    }
                }
                for (parent, item, kind) in [
                    ("cell", "OnceCell", Adt::Once),
                    ("sync", "OnceLock", Adt::Once),
                    ("cell", "LazyCell", Adt::Lazy),
                    ("sync", "LazyLock", Adt::Lazy),
                ] {
                    let Some(id) = module(parent)
                        .and_then(|m| export(tcx, m, Symbol::intern(item), DefKind::Struct))
                    else {
                        continue;
                    };
                    ids.types.insert(id, kind);
                    for &imp in tcx.inherent_impls(id) {
                        for (method, op) in [
                            ("new", if kind == Adt::Once { Builtin::OnceNew } else { Builtin::LazyNew }),
                            ("get_or_init", Builtin::OnceGetOrInit),
                            ("force", Builtin::LazyForce),
                        ] {
                            if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                ids.calls.insert(id, op);
                            }
                        }
                    }
                }
                if let Some(kind) = export(tcx, io, Symbol::intern("ErrorKind"), DefKind::Enum) {
                    ids.types.insert(kind, Adt::IoErrorKind);
                }
            }
            if cfg!(unix) && name == sym::std {
                let ffi = module("os")
                    .and_then(|m| export(tcx, m, Symbol::intern("unix"), DefKind::Mod))
                    .and_then(|m| export(tcx, m, Symbol::intern("ffi"), DefKind::Mod));
                for (ext, methods) in [
                    ("OsStrExt", ["as_bytes", "from_bytes"]),
                    ("OsStringExt", ["into_vec", "from_vec"]),
                ] {
                    let Some(ext) =
                        ffi.and_then(|m| export(tcx, m, Symbol::intern(ext), DefKind::Trait))
                    else {
                        continue;
                    };
                    for method in methods {
                        if let Some(id) = associated(tcx, ext, Symbol::intern(method)) {
                            ids.calls.insert(id, Builtin::OsBytes);
                        }
                    }
                }
                // Owned Unix strings and paths are the same byte strings.
                for (parent, item, kind, ctor) in [
                    ("ffi", "OsStr", Adt::UnixOsStr, Builtin::OsStrNew),
                    ("path", "Path", Adt::UnixPath, Builtin::PathNew),
                    ("ffi", "OsString", Adt::UnixOsStr, Builtin::OsStrNew),
                    ("path", "PathBuf", Adt::UnixPath, Builtin::PathNew),
                ] {
                    if let Some(id) = module(parent)
                        .and_then(|m| export(tcx, m, Symbol::intern(item), DefKind::Struct))
                    {
                        ids.types.insert(id, kind);
                        for &imp in tcx.inherent_impls(id) {
                            for (method, op) in [
                                ("new", ctor),
                                ("as_os_str", Builtin::OsBytes),
                                ("as_path", Builtin::OsBytes),
                                ("as_encoded_bytes", Builtin::OsBytes),
                                ("into_encoded_bytes", Builtin::OsBytes),
                                ("is_empty", Builtin::SliceEmpty),
                                ("to_path_buf", Builtin::CopyBytes),
                                ("to_os_string", Builtin::CopyBytes),
                                ("into_string", Builtin::OsToText),
                                ("to_str", Builtin::OsToText),
                                ("to_string_lossy", Builtin::OsLossy),
                            ] {
                                if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                    ids.calls.insert(id, op);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(cell) = module("cell") {
                for guard in ["Ref", "RefMut"] {
                    if let Some(id) = export(tcx, cell, Symbol::intern(guard), DefKind::Struct) {
                        ids.types.insert(id, Adt::Guard);
                    }
                }
                for owner in ["Cell", "RefCell"] {
                    let Some(id) = export(tcx, cell, Symbol::intern(owner), DefKind::Struct) else {
                        continue;
                    };
                    for &imp in tcx.inherent_impls(id) {
                        for (method, op) in [
                            ("new", Builtin::CellNew),
                            ("borrow", Builtin::CellBorrow),
                            ("borrow_mut", Builtin::CellBorrow),
                            ("get", Builtin::CellGet),
                            ("into_inner", Builtin::CellGet),
                            ("get_mut", Builtin::CellGetMut),
                            ("set", Builtin::CellSet),
                            ("replace", Builtin::CellReplace),
                        ] {
                            if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                ids.calls.insert(id, op);
                            }
                        }
                    }
                }
            }
            // Ported code is single-threaded, so a mutex is a cell whose lock
            // always succeeds: panics abort before anything can be poisoned.
            if let Some(sync) = module("sync") {
                if let Some(id) = export(tcx, sync, Symbol::intern("PoisonError"), DefKind::Struct)
                {
                    ids.types.insert(id, Adt::PoisonError);
                    for &imp in tcx.inherent_impls(id) {
                        for method in ["into_inner", "get_ref", "get_mut"] {
                            if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                ids.calls.insert(id, Builtin::Identity);
                            }
                        }
                    }
                }
                if let Some(id) = export(tcx, sync, Symbol::intern("MutexGuard"), DefKind::Struct) {
                    ids.types.insert(id, Adt::Guard);
                }
                if let Some(id) = export(tcx, sync, Symbol::intern("Mutex"), DefKind::Struct) {
                    ids.types.insert(id, Adt::Cell);
                    for &imp in tcx.inherent_impls(id) {
                        for (method, op) in
                            [("new", Builtin::CellNew), ("lock", Builtin::MutexLock)]
                        {
                            if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                ids.calls.insert(id, op);
                            }
                        }
                    }
                }
            }
            // Atomics are cells too; memory orderings have no effect.
            if let Some(atomic) = tcx.get_diagnostic_item(Symbol::intern("Atomic")) {
                ids.types.insert(atomic, Adt::Cell);
                for &imp in tcx.inherent_impls(atomic) {
                    for (method, op) in [
                        ("new", Builtin::CellNew),
                        ("load", Builtin::CellGet),
                        ("into_inner", Builtin::CellGet),
                        ("store", Builtin::AtomicStore),
                        ("swap", Builtin::CellReplace),
                        ("fetch_add", Builtin::AtomicFetchAdd),
                        ("fetch_sub", Builtin::AtomicFetchSub),
                        ("compare_exchange", Builtin::AtomicCompareExchange),
                        ("compare_exchange_weak", Builtin::AtomicCompareExchange),
                    ] {
                        if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                            ids.calls.insert(id, op);
                        }
                    }
                }
            }
            if let Some(cow) =
                module("borrow").and_then(|m| export(tcx, m, sym::Cow, DefKind::Enum))
            {
                ids.types.insert(cow, Adt::Cow);
                for &imp in tcx.inherent_impls(cow) {
                    if let Some(id) = associated(tcx, imp, Symbol::intern("into_owned")) {
                        ids.calls.insert(id, Builtin::CowIntoOwned);
                    }
                }
            }
            for (m, n, op) in [
                ("fmt", "format", Builtin::Format),
                ("__export", "must_use", Builtin::MustUse),
                ("path", "is_separator", Builtin::IsSeparator),
            ] {
                if let Some(id) =
                    module(m).and_then(|m| export(tcx, m, Symbol::intern(n), DefKind::Fn))
                {
                    ids.calls.insert(id, op);
                }
            }
            for (m, t, n, op) in [
                ("fmt", "Write", sym::write_fmt, Builtin::WriteFmt),
                ("string", "ToString", sym::to_string, Builtin::ToString),
            ] {
                if let Some(id) = module(m)
                    .and_then(|m| export(tcx, m, Symbol::intern(t), DefKind::Trait))
                    .and_then(|t| associated(tcx, t, n))
                {
                    ids.calls.insert(id, op);
                }
            }
            if let Some(id) = module("iter")
                .and_then(|m| export(tcx, m, Symbol::intern("Extend"), DefKind::Trait))
                .and_then(|t| associated(tcx, t, Symbol::intern("extend")))
            {
                ids.calls.insert(id, Builtin::Extend);
            }
            for (parent, item, kind) in [
                ("str", "Chars", Adt::Chars),
                ("str", "Lines", Adt::Lines),
                ("string", "String", Adt::String),
                ("process", "ExitCode", Adt::ExitCode),
                ("num", "ParseIntError", Adt::ParseIntError),
            ] {
                if let Some(id) = module(parent)
                    .and_then(|m| export(tcx, m, Symbol::intern(item), DefKind::Struct))
                {
                    ids.types.insert(id, kind);
                    if kind == Adt::String {
                        for &imp in tcx.inherent_impls(id) {
                            for (method, op) in [
                                ("new", Builtin::StringNew),
                                ("push", Builtin::StringPush),
                                ("push_str", Builtin::StringPush),
                                ("clear", Builtin::StringClear),
                                ("with_capacity", Builtin::WithCapacity),
                                ("into_bytes", Builtin::StrBytes),
                                ("as_bytes", Builtin::StrBytes),
                                ("as_str", Builtin::Identity),
                                ("len", Builtin::StrLen),
                                ("is_empty", Builtin::StrEmpty),
                            ] {
                                if let Some(id) = associated(tcx, imp, Symbol::intern(method)) {
                                    ids.calls.insert(id, op);
                                }
                            }
                        }
                    }
                    if kind == Adt::ExitCode {
                        for &imp in tcx.inherent_impls(id) {
                            for (name, value) in [
                                ("SUCCESS", Constant::Success),
                                ("FAILURE", Constant::Failure),
                            ] {
                                if let Some(id) = associated(tcx, imp, Symbol::intern(name)) {
                                    ids.constants.insert(id, value);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(m) = module("char") {
                for child in tcx.module_children(m) {
                    if child.ident.name == Symbol::intern("MAX")
                        && let Some(id) = child.res.opt_def_id()
                    {
                        ids.constants.insert(id, Constant::CharMax);
                    }
                }
            }
            if let Some(m) =
                module("arch").and_then(|m| export(tcx, m, Symbol::intern("aarch64"), DefKind::Mod))
            {
                let ops: HashMap<_, _> = Neon::ALL
                    .iter()
                    .map(|&op| (Symbol::intern(op.name()), op))
                    .collect();
                for child in tcx.module_children(m) {
                    if let Some(&op) = ops.get(&child.ident.name)
                        && let Some(id) = child.res.opt_def_id()
                    {
                        ids.calls.insert(id, Builtin::Neon(op));
                    }
                }
            }
        }
        crate::time::register(tcx, &mut ids);
        crate::clone::register(tcx, &mut ids);
        crate::iterators::register(tcx, &mut ids);
        ids
    }
}
