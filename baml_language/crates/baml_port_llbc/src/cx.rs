//! Crate-wide context: item names, ADT classification and type mapping.

use crate::conventions::Conventions;
use crate::facts::{Facts, GroupKey, Scope};
use crate::futures::Held;
use crate::inst::{self, FnInst, Inst, TypeInst};
use crate::iter::{Source, iterator_ty};
use crate::std_enums::StdEnum;
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use baml_parser::names;
use charon_lib::ast::{
    AssocConstId, AssocTypeId, BuiltinAdt, BuiltinPathElem, DeBruijnVar, DynPredicate, Field,
    FieldId, FileId, FnPtr, FnPtrKind, FunDecl, FunDeclId, FunSig, FunSource, GenericArgs,
    GenericParams, GlobalDeclId, IntTy, IntegerTy, ItemId, Name, PathElem, RefKind, ScalarTy,
    SpanData, TraitDeclId, TraitDeclRef, TraitImpl, TraitImplId, TraitMethodId, TraitParam,
    TraitRef, TraitRefKind, TranslatedCrate, Ty, TyKind, TypeDeclId, TypeDeclKind, TypeDeclRef,
    TypeSource, TypeVarId, UIntTy, VariantId,
};
use charon_lib::pretty::formatter::{FmtCtx, IntoFormatter};
use charon_lib::pretty::print::Pretty;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// A std error that crosses the boundary as a class of `rstd`.
#[derive(Clone, Copy)]
pub(crate) enum StdError {
    Io,
    ParseInt,
    TryFromInt,
}

/// A trait of `std::io` that is an interface of `rstd`, with the methods it
/// has there.
pub(crate) struct IoTrait {
    pub name: &'static str,
    pub methods: &'static [&'static str],
    /// The classes of `rstd` that implement it, each with the trait its type
    /// parameter needs, if it has one.
    pub classes: &'static [(&'static str, Option<&'static str>)],
}

const IO_TRAITS: [IoTrait; 3] = [
    IoTrait {
        name: "Write",
        methods: &["write", "flush", "write_all", "write_fmt"],
        classes: &[
            ("StdStream", None),
            ("BufWriter", Some("Write")),
            ("AnyWrite", None),
        ],
    },
    IoTrait {
        name: "Read",
        methods: &["read", "read_exact", "read_to_end"],
        classes: &[
            ("File", None),
            ("Stdin", None),
            ("Empty", None),
            ("BufReader", Some("Read")),
            ("Take", Some("Read")),
            ("SliceReader", None),
            ("AnyRead", None),
        ],
    },
    IoTrait {
        name: "BufRead",
        methods: &["fill_buf", "consume", "read_until"],
        classes: &[
            ("Empty", None),
            ("BufReader", Some("Read")),
            ("SliceReader", None),
        ],
    },
];

/// Support declarations the output needs; see `support.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Support {
    Some,
    Result,
    Cell,
    BigConv,
    Todo,
    /// The `rstd` namespace: std types and combinators the table maps to.
    Std,
    /// What of `rstd` only the system can do, as `rust function`s.
    Os,
    /// Its threads and locks.
    Threads,
    /// Its child processes.
    Process,
    /// Its futures.
    Futures,
    /// tokio's tasks and timers (see `tokio_table`).
    Tokio,
}

pub(crate) struct Cx<'a> {
    pub k: &'a TranslatedCrate,
    pub fmt: FmtCtx<'a>,
    /// What contexts of the crate found that holds for this one.
    pub facts: Arc<Facts>,
    /// Each name as `key` prints it.
    keys: RefCell<HashMap<Name, String>>,
    /// Each item's key, as [`Cx::item_key`] gives it.
    item_keys: RefCell<HashMap<ItemId, String>>,
    /// What [`Cx::declared_adt`] gives for each type.
    adts: RefCell<HashMap<TypeDeclId, Adt>>,
    /// What [`Cx::shares`] gives for each type.
    pub shares: RefCell<HashMap<Ty, bool>>,
    /// The types with a `Copy` impl.
    pub copy_types: std::cell::OnceCell<BTreeSet<TypeDeclId>>,
    /// The type parameters of local types that methods iterate over.
    pub iterated_params: std::cell::OnceCell<Arc<BTreeSet<(TypeDeclId, TypeVarId)>>>,
    /// The `Iterator` impl of each type that has one.
    pub iterator_impls: std::cell::OnceCell<BTreeMap<TypeDeclId, TraitImplId>>,
    /// Constructs the port does not handle, as `item: what`.
    pub holes: RefCell<BTreeSet<String>>,
    /// The emitted functions with a construct the port does not handle,
    /// which panics when it runs, and the first one of each.
    pub holed: RefCell<BTreeMap<FunDeclId, Holes>>,
    /// The source of the statement being lowered.
    pub at: std::cell::Cell<Option<SpanData>>,
    pub support: RefCell<BTreeSet<Support>>,
    /// The item being translated, for hole reports.
    pub current: RefCell<String>,
    /// Types that stay in Rust (`rust class`), with their BAML names; set
    /// once the boundary is known.
    pub rust_types: RefCell<BTreeMap<TypeInst, String>>,
    /// Uses of functions that stay in Rust (`rust function`), with their BAML names.
    pub rust_fns: RefCell<BTreeMap<FnInst, String>>,
    /// The functions with no BAML body.
    pub kept: RefCell<BTreeSet<FunDeclId>>,
    /// The `rust function` that serves each read of a handle's contents.
    pub accessors: RefCell<BTreeMap<(TypeInst, crate::boundary::Access), String>>,
    /// See [`Cx::drop_shows`].
    pub drop_shows: RefCell<HashMap<Ty, bool>>,
    /// The source of each outline of a ported function.
    pub outlined: RefCell<BTreeMap<FunDeclId, Vec<String>>>,
    /// Globals referenced by name, which need a `const` declaration.
    pub globals_used: RefCell<BTreeSet<GlobalDeclId>>,
    /// Globals whose initializer stays in Rust: BAML evaluates a `const` at
    /// startup, where calling into Rust is not allowed, so each read calls
    /// the initializer instead.
    pub rust_initialized: RefCell<BTreeMap<GlobalDeclId, FunDeclId>>,
    /// The BAML name of each local function and global, unique per namespace.
    value_names: std::cell::OnceCell<Arc<Scope>>,
    /// Where the body of each function and global is, by name: items
    /// declared inside lie within it.
    bodies: std::cell::OnceCell<HashMap<Name, Vec<SpanData>>>,
    /// Where each line starts in the text of each file asked about.
    line_starts: RefCell<HashMap<FileId, Vec<usize>>>,
    /// Classes whose fields leave a type parameter open, so a literal of
    /// one spells its type arguments.
    pub explicit_construct: RefCell<BTreeSet<String>>,
    type_names: std::cell::OnceCell<Arc<Scope>>,
    /// Associated types some impl sets to a type that can be null.
    nullable_assoc_types: std::cell::OnceCell<BTreeSet<(TraitDeclId, AssocTypeId)>>,
    /// See `Cx::changed`.
    pub changed: std::cell::OnceCell<Arc<BTreeSet<TypeDeclId>>>,
    changing_statics: std::cell::OnceCell<BTreeSet<GlobalDeclId>>,
    /// Local types with a `Drop` impl.
    pub drop_impls: std::cell::OnceCell<crate::drops::DropImpls>,
    pub written_drops: std::cell::OnceCell<crate::drops::DropImpls>,
    pub coercions: std::cell::OnceCell<Arc<crate::drops::Coercions>>,
    /// See `Cx::is_builtin_impl`.
    pub builtin_impls: RefCell<BTreeMap<TraitImplId, bool>>,
    /// See `Cx::gives_part`.
    pub part_givers: RefCell<BTreeMap<FunDeclId, bool>>,
    /// See `Cx::returns_flag`.
    pub flagged: std::cell::OnceCell<Arc<BTreeSet<FunDeclId>>>,
    /// See `Cx::in_out`.
    pub in_out: RefCell<BTreeMap<FunDeclId, Vec<usize>>>,
    pub conventions: Conventions,
    /// What [`Cx::async_fn_of`] gives for the body of each such future.
    pub async_fns: std::cell::OnceCell<HashMap<FunDeclId, FunDeclId>>,
    /// The types that could be held as [`crate::conventions::Convention::StaticRef`].
    pub only_static: RefCell<Option<BTreeSet<TypeDeclId>>>,
    /// See `Cx::holds_arguments`.
    lent: std::cell::OnceCell<BTreeSet<TypeDeclId>>,
    /// The structs that are their one field in BAML (see
    /// [`crate::newtypes::scalars`]).
    pub scalars: BTreeSet<TypeDeclId>,
    /// The copies of generic functions, by the types they are for.
    pub copies: BTreeMap<FunDeclId, String>,
    pub drop_fns: RefCell<crate::drops::DropFns>,
    /// The projections [`Cx::projection`] is finding the type of the
    /// `Self` of.
    projecting: RefCell<Vec<(TraitRef, AssocTypeId)>>,
    pub copy_ids: BTreeMap<crate::specialize::Key, FunDeclId>,
    /// The function each copy is of, and the arguments it is the copy for.
    pub copy_origins: BTreeMap<FunDeclId, (FunDeclId, GenericArgs)>,
    /// What [`crate::traits::dispatched`] gives for the boundary.
    pub dispatched: RefCell<crate::traits::Dispatched>,
    /// The impls of interfaces that have no `implements`: one gives, for a
    /// type of the interface that has bounds, a type that can implement none.
    pub unmet: RefCell<BTreeSet<TraitImplId>>,
    /// The impls whose classes of [`crate::stand_ins`] calls make.
    pub stand_ins: RefCell<BTreeSet<TraitImplId>>,
    /// Why each local type asked about is not `Send`, or `None` if it is.
    not_send: RefCell<BTreeMap<TypeDeclId, Option<String>>>,
    /// The impls for each type, in order.
    impls_by_type: std::cell::OnceCell<HashMap<TypeDeclId, Vec<TraitImplId>>>,
    /// The methods each type has outside of traits, in order.
    own_methods: std::cell::OnceCell<HashMap<TypeDeclId, Vec<FunDeclId>>>,
    /// The closures by their names.
    closures: std::cell::OnceCell<HashMap<Vec<PathElem>, TypeDeclId>>,
    /// The types that a `From` or an `Into` of one of the crates makes.
    made_here: std::cell::OnceCell<BTreeSet<TypeDeclId>>,
}

/// What a ported function has no BAML for.
#[derive(Clone, Debug)]
pub(crate) struct Holes {
    /// The first of them.
    pub what: String,
    /// The source of the statements that need them, when each has one.
    pub sites: Option<Vec<SpanData>>,
}

/// How a Rust ADT is represented.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Adt {
    Unit,
    Tuple,
    Box,
    Str,
    String,
    Vec,
    Option,
    Result,
    /// The result of `Try::branch`; `true` when the residual is an `Option`.
    ControlFlow(bool),
    Range,
    RangeFrom,
    RangeTo,
    /// One whose variants are classes of `rstd`.
    StdEnum(StdEnum),
    /// `Rc`, `Arc`: shared ownership is the BAML default.
    Shared,
    Cell,
    Struct(String),
    /// A struct that is its one field in BAML (see [`crate::newtypes::scalars`]).
    Scalar,
    UnitEnum(String),
    DataEnum(String),
    Closure,
    /// A type from outside the crate with no mapping yet.
    Foreign(String),
}

/// Whether `t`, or the integer it refers to, maps to `bigint`.
pub(crate) fn ty_is_big(t: &Ty) -> bool {
    match t.kind() {
        TyKind::Scalar(ScalarTy::Integer(i)) => is_big(*i),
        TyKind::Ref(_, t, _) => ty_is_big(t),
        _ => false,
    }
}

/// Whether the bounds of a `Range<T>` (or a reference to one) are `bigint`.
pub(crate) fn range_is_big(t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => range_is_big(t),
        TyKind::Adt(r) => r.generics.types.iter().next().is_some_and(ty_is_big),
        _ => false,
    }
}

/// Whether `t` is `&[u8]`, or another shared slice: one that is read from is
/// a `rstd.SliceReader`.
pub(crate) fn is_byte_slice(t: &Ty) -> bool {
    matches!(t.kind(), TyKind::Ref(_, t, RefKind::Shared) if matches!(t.kind(), TyKind::Slice(..)))
}

/// How a std type without a BAML declaration of its own is represented.
pub(crate) enum Foreign {
    Is(B),
    /// The type of one of its type arguments: a wrapper BAML has no need for.
    Arg(usize),
    /// A shared mutable slot, as `Cell` is.
    Cell,
    /// A `Cell` that starts as `null`: `OnceLock`, `OnceCell`.
    Once,
    /// A class of the `rstd` support namespace.
    Support(&'static str),
    /// One with the type arguments the Rust type has.
    Generic(&'static str),
    /// A class of `support/os.baml`.
    Os(&'static str),
    /// A class of `support/threads.baml`, with the type arguments given.
    Thread(&'static str),
    /// A class of `support/process.baml`.
    Process(&'static str),
    /// A class of `support/futures.baml`.
    Future(&'static str),
    /// A class of `support/tokio.baml`, with the type arguments given.
    Tokio(&'static str),
    /// An iterator over the elements of type argument 0, as a list.
    ListOf(usize),
    /// A list of lists of a type argument.
    ListsOf(usize),
    /// `Enumerate<I>`: pairs of a `usize` index and an element of `I`.
    Enumerate,
    /// `Zip<A, B>`: pairs of an element of `A` and one of `B`.
    Zip,
    /// `HashMap<K, V>` and `BTreeMap<K, V>`.
    Map,
    /// `HashSet<T>` and `BTreeSet<T>`: a map to `true`.
    Set,
    /// An iterator over the entries of a map, as a list of pairs.
    Entries,
    /// The place in a map for a key, which may be absent.
    Entry,
}

/// The std types of `std::time`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Time {
    Duration,
    Instant,
    System,
}

/// A std type that holds one number and is that number in BAML.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StdNumber {
    /// `NonZero<T>`: its `T`.
    NonZero,
    /// `Ipv4Addr`: its bits, a `u32`.
    Ipv4,
    /// `Ipv6Addr`: its bits, a `u128`.
    Ipv6,
}

/// The class of a range whose bounds are of type `bound`.
pub(crate) fn range_ty(bound: B) -> B {
    match bound {
        B::Int => B::Named("root.rstd.Range".into()),
        B::BigInt => B::Named("root.rstd.BigRange".into()),
        other => B::Apply("root.rstd.RangeOf".into(), vec![other]),
    }
}

/// The type of the bounds of the range class `t`, if it is one.
pub(crate) fn range_bound(t: &B) -> Option<B> {
    match t {
        B::Named(n) if n == "root.rstd.Range" => Some(B::Int),
        B::Named(n) if n == "root.rstd.BigRange" => Some(B::BigInt),
        B::Apply(n, t) if n == "root.rstd.RangeOf" => t.first().cloned(),
        _ => None,
    }
}

/// Standard types that are never `Send`.
const NOT_SEND: &[&str] = &[
    "alloc::rc::Rc",
    "alloc::rc::Weak",
    "alloc::rcs::rc::Rc",
    "alloc::rcs::rc::Weak",
    "core::ptr::non_null::NonNull",
    "std::sync::mutex::MutexGuard",
    "std::sync::rwlock::RwLockReadGuard",
    "std::sync::rwlock::RwLockWriteGuard",
];

/// Whether `key` names `Rc` or its `Weak`, where one std or another has them.
pub(crate) fn is_rc(key: &str) -> bool {
    key.starts_with("alloc::rc::") || key.starts_with("alloc::rcs::rc::")
}

pub(crate) fn foreign_ty(key: &str) -> Option<Foreign> {
    if let Some(class) = crate::threads::class(key) {
        return Some(Foreign::Thread(class));
    }
    if let Some(class) = crate::process::class(key) {
        return Some(Foreign::Process(class));
    }
    if let Some(class) = crate::futures::class(key) {
        return Some(Foreign::Future(class));
    }
    if let Some(mapped) = crate::tokio_table::ty(key) {
        return Some(mapped);
    }
    Some(match key {
        "std::process::ExitCode" => Foreign::Is(B::Int),
        crate::location::KEY => Foreign::Is(B::Tuple(vec![B::String, B::Int, B::Int])),
        // Unit structs and markers that carry nothing at run time.
        "core::fmt::Error"
        | "core::marker::PhantomData"
        | "core::marker::PhantomPinned"
        | "core::ops::range::RangeFull"
        | "core::sync::atomic::Ordering" => Foreign::Is(B::Null),
        "std::path::Path"
        | "std::path::PathBuf"
        | "std::path::Display"
        | "std::ffi::os_str::Display"
        | "std::ffi::os_str::OsStr"
        | "std::ffi::os_str::OsString"
        | "alloc::ffi::c_str::CString"
        | "core::ffi::c_str::CStr"
        | "core::fmt::Arguments"
        | "core::num::FpCategory"
        | "core::io::error::ErrorKind"
        | "std::io::error::ErrorKind" => Foreign::Is(B::String),
        "core::io::error::Error" | "std::io::error::Error" => Foreign::Support("IoError"),
        "std::io::stdio::Stdin" | "std::io::stdio::StdinLock" => Foreign::Support("Stdin"),
        "std::io::stdio::Stdout"
        | "std::io::stdio::StdoutLock"
        | "std::io::stdio::Stderr"
        | "std::io::stdio::StderrLock" => Foreign::Support("StdStream"),
        "core::net::ip_addr::Ipv4Addr" => Foreign::Is(B::Int),
        "core::net::ip_addr::Ipv6Addr" => Foreign::Is(B::BigInt),
        "core::time::Duration" => Foreign::Is(B::Named("baml.time.Duration".into())),
        // BAML has no monotonic clock: an `Instant` is a wall-clock time.
        "std::time::Instant" | "std::time::SystemTime" => {
            Foreign::Is(B::Named("baml.time.Instant".into()))
        }
        "std::fs::Metadata" => Foreign::Os("Metadata"),
        "std::fs::OpenOptions" => Foreign::Os("OpenOptions"),
        "std::fs::DirEntry" => Foreign::Os("DirEntry"),
        // The `kind` of a `Metadata`.
        "std::fs::FileType" => Foreign::Is(B::String),
        // The `mode` of a `Metadata`.
        "std::fs::Permissions" => Foreign::Is(B::BigInt),
        k if k.ends_with("::bufreader::BufReader") => Foreign::Generic("BufReader"),
        k if k.ends_with("::bufwriter::BufWriter") => Foreign::Generic("BufWriter"),
        k if k.ends_with("::io::util::Take") => Foreign::Generic("Take"),
        "core::cmp::Ordering" => Foreign::Is(B::Named("baml.ops.Ordering".into())),
        "core::io::util::Empty" | "std::io::util::Empty" => Foreign::Support("Empty"),
        "core::fmt::builders::DebugStruct"
        | "core::fmt::builders::DebugTuple"
        | "core::fmt::builders::DebugList" => {
            Foreign::Support("DebugBuilder")
        }
        // What either shows as, which is all that is mapped of them.
        "core::char::EscapeDebug"
        | "core::char::EscapeUnicode"
        | "core::char::EscapeDefault"
        | "core::str::iter::EscapeDefault" => Foreign::Is(B::String),
        "core::ascii::EscapeDefault" => Foreign::Is(B::Array(Box::new(B::Int))),
        crate::std_path::COMPONENT => Foreign::Is(B::String),
        "std::path::Ancestors" | "std::path::Components" | "std::env::ArgsOs" | "std::env::Args" => {
            Foreign::Is(B::Array(Box::new(B::String)))
        }
        "core::str::iter::MatchIndices" => {
            let pair = B::Tuple(vec![B::BigInt, B::String]);
            Foreign::Is(B::Array(Box::new(pair)))
        }
        "alloc::borrow::Cow"
        | "core::num::saturating::Saturating"
        | "core::num::wrapping::Wrapping"
        | "core::num::nonzero::NonZero"
        | "core::mem::maybe_uninit::MaybeUninit"
        | "core::mem::manually_drop::ManuallyDrop"
        | "core::pin::Pin"
        | "core::panic::unwind_safe::AssertUnwindSafe"
        | "core::cell::UnsafeCell"
        // Run when the global it initializes is, rather than at its first use.
        | "std::sync::lazy_lock::LazyLock" => Foreign::Arg(0),
        "core::slice::iter::Windows" | "core::slice::iter::Chunks" => Foreign::ListsOf(0),
        "core::slice::iter::ChunksExact" => Foreign::Generic("ChunksExact"),
        "core::sync::atomic::Atomic" => Foreign::Cell,
        "std::sync::once_lock::OnceLock" | "core::cell::once::OnceCell" => Foreign::Once,
        "core::num::error::TryFromIntError" => Foreign::Support("TryFromIntError"),
        "core::array::TryFromSliceError" => Foreign::Support("TryFromSliceError"),
        "core::char::TryFromCharError" => Foreign::Support("TryFromCharError"),
        "core::num::error::ParseIntError" => Foreign::Support("ParseIntError"),
        "core::str::error::Utf8Error" => Foreign::Support("Utf8Error"),
        "alloc::string::FromUtf8Error" => Foreign::Support("FromUtf8Error"),
        "core::str::lossy::Utf8Chunk" => Foreign::Support("Utf8Chunk"),
        "core::str::lossy::Utf8Chunks" => {
            Foreign::Is(B::Array(Box::new(B::Named("root.rstd.Utf8Chunk".into()))))
        }
        "std::path::StripPrefixError" => Foreign::Support("StripPrefixError"),
        "core::fmt::Formatter" => Foreign::Support("Formatter"),
        "core::slice::iter::Iter"
        | "core::slice::iter::IterMut"
        | "alloc::vec::into_iter::IntoIter"
        | "alloc::vec::drain::Drain"
        | "core::array::iter::IntoIter"
        | "core::option::Iter"
        | "core::option::IntoIter"
        | "alloc::collections::vec_deque::VecDeque"
        | "alloc::collections::btree::set::Union"
        | "alloc::collections::btree::set::Intersection"
        | "alloc::collections::btree::set::Difference"
        | "alloc::collections::btree::set::SymmetricDifference"
        | "alloc::collections::btree::set::Iter"
        | "alloc::collections::btree::set::IntoIter"
        | "alloc::collections::btree::map::Keys"
        | "alloc::collections::btree::map::IntoKeys"
        | "std::collections::hash::map::Keys"
        | "std::collections::hash::map::IntoKeys"
        | "std::collections::hash::set::Iter"
        | "std::collections::hash::set::IntoIter"
        | "std::collections::hash::set::Difference"
        | "std::collections::hash::set::SymmetricDifference"
        | "std::collections::hash::set::Union"
        | "std::collections::hash::set::Intersection"
        | "core::iter::sources::empty::Empty"
        | "core::iter::sources::once::Once" => Foreign::ListOf(0),
        // The items it replaced, of the type of those it puts there.
        "alloc::vec::splice::Splice" => Foreign::Arg(0),
        "alloc::collections::btree::map::Values"
        | "alloc::collections::btree::map::ValuesMut"
        | "alloc::collections::btree::map::IntoValues"
        | "std::collections::hash::map::Values"
        | "std::collections::hash::map::ValuesMut"
        | "std::collections::hash::map::IntoValues" => Foreign::ListOf(1),
        "alloc::collections::btree::map::Iter"
        | "alloc::collections::btree::map::IterMut"
        | "alloc::collections::btree::map::IntoIter"
        | "std::collections::hash::map::Iter"
        | "std::collections::hash::map::IterMut"
        | "std::collections::hash::map::IntoIter" => Foreign::Entries,
        "std::collections::hash::map::Entry" | "alloc::collections::btree::map::entry::Entry" => {
            Foreign::Entry
        }
        "core::iter::adapters::rev::Rev"
        | "core::iter::adapters::skip::Skip"
        | "core::iter::adapters::take::Take"
        | "core::iter::adapters::step_by::StepBy"
        | "core::iter::adapters::copied::Copied"
        | "core::iter::adapters::cloned::Cloned"
        | "core::iter::adapters::fuse::Fuse"
        | "core::iter::adapters::peekable::Peekable" => Foreign::Arg(0),
        "core::str::iter::CharIndices" => {
            Foreign::Is(B::Array(Box::new(B::Tuple(vec![B::BigInt, B::String]))))
        }
        "core::str::iter::Chars"
        | "core::str::iter::Lines"
        | "core::str::iter::Split"
        | "core::str::iter::SplitTerminator"
        | "core::str::iter::SplitWhitespace"
        | "std::env::SplitPaths"
        | "core::str::iter::SplitAsciiWhitespace" => Foreign::Is(B::Array(Box::new(B::String))),
        "core::str::iter::Bytes" => Foreign::Is(B::Array(Box::new(B::Int))),
        "core::iter::adapters::enumerate::Enumerate" => Foreign::Enumerate,
        "core::iter::adapters::zip::Zip" => Foreign::Zip,
        "std::collections::hash::map::HashMap" | "alloc::collections::btree::map::BTreeMap" => {
            Foreign::Map
        }
        "std::collections::hash::set::HashSet" | "alloc::collections::btree::set::BTreeSet" => {
            Foreign::Set
        }
        _ => return None,
    })
}

/// OS strings and paths, with the path the shim names each by.
const OS_TEXT: &[(&str, &str)] = &[
    ("std::path::Path", "::std::path::Path"),
    ("std::path::PathBuf", "::std::path::PathBuf"),
    ("std::ffi::os_str::OsStr", "::std::ffi::OsStr"),
    ("std::ffi::os_str::OsString", "::std::ffi::OsString"),
];

/// The element type of an iterator represented as a list.
pub(crate) fn element_of_option(t: &B) -> Option<B> {
    match t {
        B::Optional(t) => Some((**t).clone()),
        _ => None,
    }
}

pub(crate) fn element(t: B) -> B {
    match t {
        B::Array(t) => *t,
        _ => B::Unknown,
    }
}

pub(crate) fn is_big(t: IntegerTy) -> bool {
    matches!(
        t,
        IntegerTy::Unsigned(UIntTy::U64 | UIntTy::Usize | UIntTy::U128)
            | IntegerTy::Signed(IntTy::I128)
    )
}

/// How the `T` of a `Result<T, E>` comes from a binding that returns the
/// error apart; see [`Cx::apart`].
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Apart {
    /// As a `T?`, `null` beside an error.
    Value,
    /// Not at all: it is `()`.
    Unit,
    /// As a `T`, which can itself be `null`.
    Nullable,
    /// As a `T?`, of an `Option<Result<T, E>>`: `null` also when there is
    /// no error, for `None`.
    Inner,
}

impl<'a> Cx<'a> {
    pub(crate) fn new(k: &'a TranslatedCrate) -> Self {
        Cx {
            k,
            fmt: k.into_fmt(),
            facts: Arc::default(),
            keys: RefCell::default(),
            item_keys: RefCell::default(),
            adts: RefCell::default(),
            shares: RefCell::default(),
            copy_types: std::cell::OnceCell::new(),
            iterated_params: std::cell::OnceCell::new(),
            iterator_impls: std::cell::OnceCell::new(),
            holes: RefCell::default(),
            holed: RefCell::default(),
            at: std::cell::Cell::new(None),
            support: RefCell::default(),
            current: RefCell::default(),
            rust_types: RefCell::default(),
            async_fns: std::cell::OnceCell::new(),
            rust_fns: RefCell::default(),
            kept: RefCell::default(),
            accessors: RefCell::default(),
            drop_shows: RefCell::default(),
            outlined: RefCell::default(),
            globals_used: RefCell::default(),
            rust_initialized: RefCell::default(),
            value_names: std::cell::OnceCell::new(),
            explicit_construct: RefCell::default(),
            bodies: std::cell::OnceCell::new(),
            line_starts: RefCell::default(),
            type_names: std::cell::OnceCell::new(),
            nullable_assoc_types: std::cell::OnceCell::new(),
            changed: std::cell::OnceCell::new(),
            changing_statics: std::cell::OnceCell::new(),
            drop_impls: std::cell::OnceCell::new(),
            written_drops: std::cell::OnceCell::new(),
            coercions: std::cell::OnceCell::new(),
            builtin_impls: RefCell::default(),
            part_givers: RefCell::default(),
            flagged: std::cell::OnceCell::new(),
            in_out: RefCell::default(),
            conventions: Conventions::default(),
            only_static: RefCell::new(None),
            lent: std::cell::OnceCell::new(),
            scalars: BTreeSet::new(),
            copies: BTreeMap::new(),
            drop_fns: RefCell::default(),
            projecting: RefCell::default(),
            copy_ids: BTreeMap::new(),
            copy_origins: BTreeMap::new(),
            dispatched: RefCell::default(),
            unmet: RefCell::default(),
            stand_ins: RefCell::default(),
            not_send: RefCell::default(),
            impls_by_type: std::cell::OnceCell::new(),
            own_methods: std::cell::OnceCell::new(),
            closures: std::cell::OnceCell::new(),
            made_here: std::cell::OnceCell::new(),
        }
    }

    /// Whether items live in per-crate, per-module namespaces; a single
    /// crate is ported to the package root.
    fn namespaced(&self) -> bool {
        *self.facts.namespaced.get_or_init(|| {
            let local = self.k.fun_decls.iter().filter(|d| d.item_meta.is_local);
            let crates: BTreeSet<_> = local.map(|d| d.item_meta.name.first()).collect();
            crates.len() > 1
        })
    }

    /// The type `t` is a shared reference to, if its handles hold just that.
    pub(crate) fn static_ref<'t>(&self, t: &'t Ty) -> Option<&'t TypeDeclRef> {
        match t.kind() {
            TyKind::Ref(_, inner, RefKind::Shared) => match inner.kind() {
                TyKind::Adt(r) if self.conventions.static_refs.contains(&r.id) => Some(r),
                _ => None,
            },
            _ => None,
        }
    }

    /// Why a BEP-092 handle can't hold the local type `id`: it is not
    /// `Send`, or has no size known at compile time.
    pub(crate) fn handle_blocker(&self, t: &TypeInst) -> Option<String> {
        let id = t.id;
        if self.is_hidden(id) {
            return self.hidden_blocker(t);
        }
        if let Some(why) = self.not_send(id) {
            return Some(format!("not Send: {why}"));
        }
        let TypeDeclKind::Struct(fields) = &self.k.type_decls.get(id)?.kind else {
            return None;
        };
        let last = fields.iter().last()?;
        let unsized_ty = match last.ty.kind() {
            TyKind::Slice(..) | TyKind::DynTrait(_) => true,
            TyKind::Adt(r) => self.adt(r) == Adt::Str,
            _ => false,
        };
        unsized_ty.then(|| format!("unsized: {}", self.ty_str(&last.ty)))
    }

    /// Whether `id` is a type of a crate kept in Rust that no translation
    /// has the contents of: the crates that were translated declare it
    /// with private fields, as they see it.
    pub(crate) fn is_hidden(&self, id: TypeDeclId) -> bool {
        self.k.type_decls.get(id).is_some_and(|d| {
            d.item_meta.is_local
                && matches!(d.kind, TypeDeclKind::Opaque)
                && matches!(d.src, TypeSource::Normal)
        })
    }

    /// [`Self::handle_blocker`] for a use of a hidden type (see
    /// [`Self::is_hidden`]), which has no fields to tell by: what rustc
    /// found for the declaration, which Charon's driver wrote down (patch
    /// 0008 of the fork). For a type with parameters that is what holds
    /// when it does for each of them, so the arguments of the use decide.
    fn hidden_blocker(&self, t: &TypeInst) -> Option<String> {
        let decl = &self.k.type_decls[t.id];
        let Some(markers) = &decl.marker_traits else {
            return Some("its translation does not say whether it is Send".into());
        };
        if !markers.is_sized {
            return Some("unsized".into());
        }
        if !markers.is_send {
            return Some("not Send: rustc finds no Send for it".into());
        }
        let mut seen = BTreeSet::new();
        let held = t.args.types.iter();
        let mut whys = held.filter_map(|a| self.ty_not_send(a, t.id, &mut seen));
        whys.next().map(|why| format!("not Send: {why}"))
    }

    /// Why the local type `id` is not `Send`, or `None` if it is: it holds a
    /// raw pointer, a trait object, an `Rc` or `NonNull`, or such a type, and
    /// has no `unsafe impl Send`. A type parameter counts as `Send`.
    pub(crate) fn not_send(&self, id: TypeDeclId) -> Option<String> {
        if let Some(known) = self.not_send.borrow().get(&id) {
            return known.clone();
        }
        let mut seen = BTreeSet::new();
        let why = self.holds_not_send(id, &mut seen);
        let mut known = self.not_send.borrow_mut();
        if why.is_some() {
            // Which of the others are in the way is not known: the search
            // stopped at the first, and went into each type once.
            known.insert(id, why.clone());
        } else {
            known.extend(seen.into_iter().map(|t| (t, None)));
        }
        why
    }

    /// [`Self::not_send`] for a type a search from another reached, which
    /// has gone into `seen`. A type that holds itself is `Send` if nothing
    /// else says otherwise.
    fn holds_not_send(&self, id: TypeDeclId, seen: &mut BTreeSet<TypeDeclId>) -> Option<String> {
        if let Some(None) = self.not_send.borrow().get(&id) {
            return None;
        }
        if !seen.insert(id) {
            return None;
        }
        let declared_send = self
            .impls_for(id)
            .any(|imp| self.item_key(imp.impl_trait.id) == "core::marker::Send");
        if declared_send {
            return None;
        }
        let decl = self.k.type_decls.get(id)?;
        if self.is_hidden(id) {
            // What it holds of its arguments, the type that names them says.
            let send = decl.marker_traits.as_ref().is_some_and(|m| m.is_send);
            return (!send).then(|| "rustc finds no Send for it".to_owned());
        }
        let mut fields = vec![];
        decl.kind.visit_once(|f: &Field| fields.push(f.ty.clone()));
        if let TypeDeclKind::Alias(t) = &decl.kind {
            fields.push(t.clone());
        }
        fields.iter().find_map(|t| self.ty_not_send(t, id, seen))
    }

    /// Why a field of type `t` in the type `owner` is not `Send`. A function
    /// pointer is, whatever its signature.
    fn ty_not_send(
        &self,
        t: &Ty,
        owner: TypeDeclId,
        seen: &mut BTreeSet<TypeDeclId>,
    ) -> Option<String> {
        match t.kind() {
            TyKind::RawPtr(..) => Some(format!("raw pointer {}", self.ty_str(t))),
            TyKind::DynTrait(p) if !self.dyn_is_send(p) => {
                Some(format!("trait object {}", self.ty_str(t)))
            }
            TyKind::Adt(r) => {
                let own = if r.id == owner || r.builtin.is_some() {
                    None
                } else {
                    let key = self.item_key(r.id);
                    if NOT_SEND.contains(&key.as_str()) {
                        Some(key)
                    } else if self
                        .k
                        .type_decls
                        .get(r.id)
                        .is_some_and(|d| d.item_meta.is_local)
                    {
                        self.holds_not_send(r.id, seen)
                            .map(|w| format!("{key}: {w}"))
                    } else {
                        None
                    }
                };
                own.or_else(|| {
                    r.generics
                        .types
                        .iter()
                        .find_map(|a| self.ty_not_send(a, owner, seen))
                })
            }
            TyKind::Ref(_, inner, _) | TyKind::Slice(inner, _) | TyKind::Array(inner, ..) => {
                self.ty_not_send(inner, owner, seen)
            }
            _ => None,
        }
    }

    /// Whether `dyn ...` names `Send` among its bounds or their supertraits.
    fn dyn_is_send(&self, p: &DynPredicate) -> bool {
        let mut seen = BTreeSet::new();
        let mut work: Vec<TraitDeclId> = p
            .binder
            .params
            .trait_clauses
            .iter()
            .map(|c| c.trait_.skip_binder.id)
            .collect();
        while let Some(id) = work.pop() {
            if !seen.insert(id) {
                continue;
            }
            if self.item_key(id) == "core::marker::Send" {
                return true;
            }
            if let Some(d) = self.k.trait_decls.get(id) {
                work.extend(d.implied_clauses.iter().map(|c| c.trait_.skip_binder.id));
            }
        }
        false
    }

    /// Whether a value of `t` holds a `rust class`, which BAML can't construct.
    pub(crate) fn mentions_rust_type(&self, t: &Ty) -> bool {
        let mut found = false;
        t.visit_once(|r: &TypeDeclRef| found |= self.rust_type_ref(r).is_some());
        found
    }

    /// The `rust class` a use of a type is, if it stays in Rust.
    pub(crate) fn rust_type_ref(&self, r: &TypeDeclRef) -> Option<String> {
        Some(Self::qualify(&self.ns_of(r.id), &self.rust_type_name(r)?))
    }

    /// The name of the `rust class` a use of a type is, in its namespace.
    pub(crate) fn rust_type_name(&self, r: &TypeDeclRef) -> Option<String> {
        if let Some(class) = crate::os::handle(self, r.id) {
            return Some(class.to_owned());
        }
        let types = self.rust_types.borrow();
        inst::type_use(self, r)
            .and_then(|t| types.get(&t))
            .or_else(|| types.get(&Inst::whole(r.id)))
            .cloned()
    }

    /// The `rust function` BAML calls for a use of a function kept in Rust.
    pub(crate) fn rust_fn_ref(&self, f: &FnInst) -> Option<String> {
        let name = self.rust_fns.borrow().get(f)?.clone();
        Some(Self::qualify(&self.ns_of(f.id), &name))
    }

    /// The `rust function` a call runs, when it calls a use kept in Rust.
    pub(crate) fn rust_call_ref(&self, f: &FnPtr) -> Option<String> {
        self.rust_fn_ref(&inst::fn_call(self, f)?)
    }

    /// Names the types and function uses the boundary keeps in Rust. A use
    /// of a generic item is named for the item and its type arguments,
    /// `ParseResult__HiArgs`, numbered when that is already taken.
    pub(crate) fn bind_rust(&self, b: &crate::boundary::Boundary) {
        // Every item's name is taken in its namespace, the one of its group.
        let (values, types) = (self.value_scope(), self.type_scope());
        let mut taken: BTreeSet<GroupKey> = BTreeSet::new();
        let mut name = |ns: Vec<String>, base: String, key: &str| {
            if key.is_empty() {
                return base;
            }
            let stem = format!("{base}__{}", inst::mangle(key));
            let mut at = (ns, stem.clone());
            for n in 2.. {
                if !values.has(&at) && !types.has(&at) && taken.insert(at.clone()) {
                    break;
                }
                at.1 = format!("{stem}_{n}");
            }
            at.1
        };
        self.kept.borrow_mut().extend(b.unportable.keys());
        let types = b.bound_types.keys().map(|t| {
            let n = name(self.ns_of(t.id), self.type_name(t.id), t.key());
            (t.clone(), n)
        });
        self.rust_types
            .borrow_mut()
            .extend(types.collect::<Vec<_>>());
        let fns = b.bound_fns.keys().map(|f| {
            let n = name(self.ns_of(f.id), self.fn_name(f.id), f.key());
            (f.clone(), n)
        });
        self.rust_fns.borrow_mut().extend(fns.collect::<Vec<_>>());
        let types = self.rust_types.borrow();
        let accessors = b.accessors.iter().map(|(t, a)| {
            let of = types.get(t).cloned();
            let of = of.unwrap_or_else(|| self.type_name(t.id));
            let name = crate::boundary::accessor_name(self, &of, t, a);
            ((t.clone(), a.clone()), name)
        });
        self.accessors.replace(accessors.collect());
        let sources = b.outlines.iter().map(|(f, os)| {
            let sources = os.iter().map(|o| o.source.clone()).collect();
            (*f, sources)
        });
        self.outlined.borrow_mut().extend(sources);
        // It depends on what stays in Rust.
        self.in_out.borrow_mut().clear();
    }

    /// The `rust function` that serves the read `a` of the handle `r`, when
    /// there is one.
    pub(crate) fn accessor(&self, r: &TypeDeclRef, a: &crate::boundary::Access) -> Option<String> {
        let accessors = self.accessors.borrow();
        let found = |t: TypeInst| accessors.get(&(t, a.clone())).cloned();
        let name = found(Inst::whole(r.id)).or_else(|| found(inst::type_use(self, r)?))?;
        Some(Self::qualify(&self.ns_of(r.id), &name))
    }

    pub(crate) fn hole(&self, what: impl Into<String>) -> crate::ir::Expr {
        let what = what.into();
        self.holes
            .borrow_mut()
            .insert(format!("{}: {what}", self.current.borrow()));
        self.need(Support::Todo);
        crate::ir::Expr::Hole(what, None, self.at.get())
    }

    pub(crate) fn need(&self, s: Support) {
        if matches!(s, Support::Os | Support::Threads | Support::Futures) {
            self.need(Support::Std);
        }
        if s == Support::Process {
            self.need(Support::Os);
        }
        if s == Support::Std {
            self.need(Support::Result);
            self.need(Support::Cell);
            self.need(Support::Some);
            self.need(Support::BigConv);
        }
        self.support.borrow_mut().insert(s);
    }

    /// Runs `f` without recording holes or support needs, for types that may never be printed.
    pub(crate) fn quiet<T>(&self, f: impl FnOnce() -> T) -> T {
        let (holes, support) = (self.holes.take(), self.support.take());
        let r = f();
        self.holes.replace(holes);
        self.support.replace(support);
        r
    }

    /// The full path of a name, the key the std table matches on.
    pub(crate) fn key(&self, n: &Name) -> String {
        if let Some(key) = self.keys.borrow().get(n) {
            return key.clone();
        }
        let key = n.to_string_with_ctx(&self.fmt);
        self.keys.borrow_mut().insert(n.clone(), key.clone());
        key
    }

    /// Whether generated code inside the item's crate can name it once the
    /// port's patched copy of that crate makes every item `pub(crate)`: an
    /// item declared inside a function body or an anonymous `const _` block
    /// has no path.
    ///
    /// A module can share its path with a function (`rg::search` is both),
    /// so an item is inside a body only when its span is.
    pub(crate) fn nameable(&self, id: impl Into<ItemId>) -> bool {
        self.has_path(id.into(), false)
    }

    /// [`Self::nameable`]; with `through_consts`, whether `id` is inside no
    /// The source at `at` and what is before it on its line, when it is
    /// within one line of a file that was read.
    pub(crate) fn source_at(&self, at: &SpanData) -> Option<(&'a str, &'a str)> {
        if at.beg.line != at.end.line {
            return None;
        }
        let text = self.k.files.get(at.file_id)?.contents.as_deref()?;
        let mut known = self.line_starts.borrow_mut();
        let starts = known.entry(at.file_id).or_insert_with(|| {
            let after = text.match_indices('\n').map(|(i, _)| i + 1);
            std::iter::once(0).chain(after).collect()
        });
        let line = &text[*starts.get(at.beg.line.checked_sub(1)? as usize)?..];
        let line = line.split('\n').next()?;
        // Columns count characters.
        let byte = |col: u32| {
            let chars = line.char_indices().map(|(i, _)| i);
            chars.chain([line.len()]).nth(col as usize)
        };
        let (from, to) = (byte(at.beg.col)?, byte(at.end.col)?);
        Some((line.get(..from)?, line.get(from..to)?))
    }

    /// function body, whatever anonymous `const _` blocks it is in.
    fn has_path(&self, id: ItemId, through_consts: bool) -> bool {
        let bodies = self.bodies.get_or_init(|| {
            let mut out: HashMap<Name, Vec<SpanData>> = HashMap::new();
            let funs = self.k.fun_decls.iter().map(|d| &d.item_meta);
            let globals = self.k.global_decls.iter().map(|d| &d.item_meta);
            for m in funs.chain(globals) {
                out.entry(m.name.clone()).or_default().push(m.span.data());
            }
            out
        });
        let name = self.k.item_name(id);
        let is_anonymous = |e: &PathElem| matches!(e, PathElem::Ident(s, _) if s.as_str() == "_");
        let anonymous = name.elems().any(is_anonymous);
        let span = self.k.get_item(id).map(|i| i.item_meta().span.data());
        let within = |outer: &SpanData| {
            span.is_none_or(|s| {
                s.file_id == outer.file_id
                    && (s.beg.line, s.beg.col) >= (outer.beg.line, outer.beg.col)
                    && (s.end.line, s.end.col) <= (outer.end.line, outer.end.col)
            })
        };
        let mut parent = name.parent();
        while let Some(p) = parent {
            let skipped = through_consts && p.elems().last().is_some_and(is_anonymous);
            if !skipped && bodies.get(p).is_some_and(|spans| spans.iter().any(within)) {
                return false;
            }
            parent = p.parent();
        }
        through_consts || !anonymous
    }

    /// Whether code outside its crate calls the method `d`, which has no
    /// path, through its type: its impl is in an anonymous `const _` block,
    /// as a derive writes one, and it is a method of a trait, or a public
    /// one of the type's own. The types the impl names must have paths.
    pub(crate) fn reached_through_type(&self, d: &FunDecl) -> bool {
        let mut named = true;
        let mut note = |id: &TypeDeclId| named &= self.nameable(*id);
        let through = match &d.src {
            FunSource::TraitImpl {
                impl_ref,
                trait_ref,
                ..
            } => {
                let header = &self.k.trait_impls[impl_ref.id].impl_trait;
                header.generics.visit_once(&mut note);
                self.nameable(trait_ref.id)
            }
            FunSource::InherentImpl { self_ty } => {
                self_ty.visit_once(&mut note);
                d.item_meta.attr_info.public
            }
            _ => false,
        };
        through && named && self.has_path(d.def_id.into(), true)
    }

    pub(crate) fn item_key(&self, id: impl Into<ItemId>) -> String {
        let id = id.into();
        if let Some(key) = self.item_keys.borrow().get(&id) {
            return key.clone();
        }
        let key = self.key(self.k.item_name(id));
        self.item_keys.borrow_mut().insert(id, key.clone());
        key
    }

    /// Last identifier of an item path, without Charon's `#N` disambiguator.
    pub(crate) fn short(&self, id: impl Into<ItemId>) -> String {
        let n = self.k.item_name(id);
        n.elems()
            .rev()
            .find_map(|e| match e {
                PathElem::Ident(s, _) => Some(s.to_string()),
                _ => None,
            })
            .unwrap_or_else(|| self.key(n))
    }

    pub(crate) fn ty_str(&self, t: &Ty) -> String {
        t.to_string_with_ctx(&self.fmt)
    }

    pub(crate) fn adt(&self, r: &TypeDeclRef) -> Adt {
        match r.builtin {
            Some(BuiltinAdt::Tuple) => {
                return if r.generics.types.is_empty() {
                    Adt::Unit
                } else {
                    Adt::Tuple
                };
            }
            Some(BuiltinAdt::Box) => return Adt::Box,
            Some(BuiltinAdt::Str) => return Adt::Str,
            None => {}
        }
        if let Some(known) = self.adts.borrow().get(&r.id) {
            return known.clone();
        }
        let key = self.item_key(r.id);
        if key == "core::ops::control_flow::ControlFlow" {
            return match self.residual(&r.generics.types[TypeVarId::new(0)]) {
                Some(is_option) => Adt::ControlFlow(is_option),
                None => Adt::StdEnum(StdEnum::Flow),
            };
        }
        let adt = self.declared_adt(r.id, key);
        self.adts.borrow_mut().insert(r.id, adt.clone());
        adt
    }

    /// Whether `t` is what `Try::branch` breaks with for a `Result`, or for an
    /// `Option` (`true`): one that can't hold a value.
    fn residual(&self, t: &Ty) -> Option<bool> {
        let (adt, r) = self.adt_of(t)?;
        let is_option = match adt {
            Adt::Option => true,
            Adt::Result => false,
            _ => return None,
        };
        let held = &r.generics.types[TypeVarId::new(0)];
        self.is_never(held).then_some(is_option)
    }

    /// Whether `t` has no values.
    pub(crate) fn is_never(&self, t: &Ty) -> bool {
        match t.kind() {
            TyKind::Never => true,
            TyKind::Adt(r) => self.item_key(r.id) == "core::convert::Infallible",
            _ => false,
        }
    }

    /// [`Cx::adt`] of the type `id`, called `key`, whatever its arguments.
    fn declared_adt(&self, id: TypeDeclId, key: String) -> Adt {
        match key.as_str() {
            "core::option::Option" => return Adt::Option,
            "core::result::Result" => return Adt::Result,
            "alloc::vec::Vec" => return Adt::Vec,
            "alloc::string::String" => return Adt::String,
            "alloc::boxed::Box" => return Adt::Box,
            "alloc::rc::Rc"
            | "alloc::sync::Arc"
            | "alloc::rcs::arc::Arc"
            | "alloc::rcs::rc::Rc"
            // What a weak one refers to stays for as long as it does.
            | "alloc::sync::Weak"
            | "alloc::rcs::arc::Weak"
            | "alloc::rcs::rc::Weak" => {
                return Adt::Shared;
            }
            "core::cell::Cell" | "core::cell::RefCell" => return Adt::Cell,
            // An inclusive range keeps its end exclusive, as `end + 1`.
            "core::ops::range::Range" | "core::ops::range::RangeInclusive" => return Adt::Range,
            "core::ops::range::RangeFrom" => return Adt::RangeFrom,
            "core::ops::range::RangeTo" | "core::ops::range::RangeToInclusive" => {
                return Adt::RangeTo;
            }
            "core::ops::range::Bound" => return Adt::StdEnum(StdEnum::Bound),
            "core::task::poll::Poll" => return Adt::StdEnum(StdEnum::Poll),
            _ => {}
        }
        if self.scalars.contains(&id) {
            return Adt::Scalar;
        }
        let Some(decl) = self.k.type_decls.get(id) else {
            return Adt::Foreign(key);
        };
        if let TypeSource::Closure { .. } = decl.src {
            return Adt::Closure;
        }
        if !decl.item_meta.is_local {
            return Adt::Foreign(key);
        }
        let short = self.type_ref(id);
        match &decl.kind {
            TypeDeclKind::Struct(_) => Adt::Struct(short),
            TypeDeclKind::Enum(vs) if vs.iter().all(|v| v.fields.is_empty()) => {
                Adt::UnitEnum(short)
            }
            TypeDeclKind::Enum(_) => Adt::DataEnum(short),
            _ => Adt::Foreign(key),
        }
    }

    pub(crate) fn adt_of(&self, t: &Ty) -> Option<(Adt, TypeDeclRef)> {
        match t.kind() {
            TyKind::Adt(r) => Some((self.adt(r), r.clone())),
            TyKind::Ref(_, t, _) => self.adt_of(t),
            _ => None,
        }
    }

    pub(crate) fn variant_name(&self, id: TypeDeclId, v: VariantId) -> String {
        match &self.k.type_decls[id].kind {
            TypeDeclKind::Enum(_) if self.item_key(id) == crate::std_path::COMPONENT => {
                crate::std_path::component_text(v).into()
            }
            TypeDeclKind::Enum(vs) => vs[v].name.clone(),
            _ => format!("V{}", v.index()),
        }
    }

    pub(crate) fn field_name(&self, id: TypeDeclId, v: Option<VariantId>, f: FieldId) -> String {
        let decl = &self.k.type_decls[id];
        let fields = match (&decl.kind, v) {
            (TypeDeclKind::Struct(fs), _) => fs,
            (TypeDeclKind::Enum(vs), Some(v)) => &vs[v].fields,
            _ => return format!("_{}", f.index()),
        };
        positional_or_named(&fields[f], f)
    }

    /// Records that a literal of class `t` (the struct `id`, or its variant
    /// `v`) must spell its type arguments, when its fields cannot fix them.
    pub(crate) fn note_construct(&self, t: &B, id: TypeDeclId, v: Option<VariantId>) {
        let B::Apply(name, _) = t else {
            return;
        };
        let d = &self.k.type_decls[id];
        let fields = match (&d.kind, v) {
            (TypeDeclKind::Struct(fs), None) => fs,
            (TypeDeclKind::Enum(vs), Some(v)) => &vs[v].fields,
            _ => return,
        };
        let mut fixed = BTreeSet::new();
        for f in fields {
            inferable_vars(&self.quiet(|| self.ty(&f.ty, &d.generics)), &mut fixed);
        }
        if self
            .class_type_params(&d.generics)
            .iter()
            .any(|p| !fixed.contains(&p.name))
        {
            self.explicit_construct.borrow_mut().insert(name.clone());
        }
    }

    /// The class of an enum variant.
    pub(crate) fn variant_class(&self, enum_name: &str, id: TypeDeclId, v: VariantId) -> String {
        format!("{enum_name}_{}", self.variant_name(id, v))
    }

    pub(crate) fn is_option(&self, t: &Ty) -> bool {
        matches!(t.kind(), TyKind::Adt(r) if self.adt(r) == Adt::Option)
    }

    /// The borrowed type of `r` when it is a `Cow` of text: `str` or an OS
    /// string or path, which BAML holds as a `string`.
    pub(crate) fn cow_text<'t>(&self, r: &'t TypeDeclRef) -> Option<&'t Ty> {
        if !matches!(self.adt(r), Adt::Foreign(k) if k == "alloc::borrow::Cow") {
            return None;
        }
        let inner = r.generics.types.iter().next()?;
        match inner.kind() {
            TyKind::Adt(i) if self.adt(i) == Adt::Str || self.os_text(i).is_some() => Some(inner),
            _ => None,
        }
    }

    /// The std time type `r` is, which BAML holds as a `baml.time` class.
    pub(crate) fn time(&self, r: &TypeDeclRef) -> Option<Time> {
        match self.adt(r) {
            Adt::Foreign(k) => match k.as_str() {
                "core::time::Duration" => Some(Time::Duration),
                "std::time::Instant" => Some(Time::Instant),
                "std::time::SystemTime" => Some(Time::System),
                _ => None,
            },
            _ => None,
        }
    }

    /// The std type `r` is that is a number in BAML, and crosses as one.
    pub(crate) fn std_number(&self, r: &TypeDeclRef) -> Option<StdNumber> {
        match self.adt(r) {
            Adt::Foreign(k) => match k.as_str() {
                "core::num::nonzero::NonZero" => Some(StdNumber::NonZero),
                "core::net::ip_addr::Ipv4Addr" => Some(StdNumber::Ipv4),
                "core::net::ip_addr::Ipv6Addr" => Some(StdNumber::Ipv6),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether `r` is a std type that is plain data with a rule of its own
    /// for crossing by value.
    pub(crate) fn is_std_data(&self, r: &TypeDeclRef) -> bool {
        self.std_number(r).is_some() || self.int_range(r).is_some() || self.is_ordering(r)
    }

    /// Whether `r` is `cmp::Ordering`, which is `baml.ops.Ordering` in BAML.
    pub(crate) fn is_ordering(&self, r: &TypeDeclRef) -> bool {
        matches!(self.adt(r), Adt::Foreign(k) if k == "core::cmp::Ordering")
    }

    /// The keys of the std map or set `r`, and the values of a map, when it
    /// is one a binding can collect: an ordered one, or a hashed one with
    /// the hasher std gives it. It crosses by value as a list of entries,
    /// which is what a binding has for a BAML map.
    pub(crate) fn std_entries<'t>(&self, r: &'t TypeDeclRef) -> Option<(&'t Ty, Option<&'t Ty>)> {
        let Adt::Foreign(key) = self.adt(r) else {
            return None;
        };
        let arg = |i: usize| r.generics.types.get(TypeVarId::new(i));
        // What follows the keys and the values: a hasher, or an allocator.
        let (is_map, rest) = match foreign_ty(&key)? {
            Foreign::Map => (true, 2),
            Foreign::Set => (false, 1),
            _ => return None,
        };
        let std_made = |t: &Ty| {
            matches!(t.kind(), TyKind::Adt(of) if matches!(
                self.item_key(of.id).as_str(),
                "std::hash::random::RandomState" | "alloc::alloc::Global"
            ))
        };
        if !r.generics.types.iter().skip(rest).all(std_made) {
            return None;
        }
        Some((arg(0)?, if is_map { Some(arg(1)?) } else { None }))
    }

    /// The type of the bounds of `r`, a `Range` or a `RangeInclusive` of
    /// integers, and whether it is the latter: plain data, which crosses by
    /// value as the class BAML has for it.
    pub(crate) fn int_range<'t>(&self, r: &'t TypeDeclRef) -> Option<(&'t Ty, bool)> {
        if self.adt(r) != Adt::Range {
            return None;
        }
        let bound = r.generics.types.iter().next()?;
        let inclusive = self.item_key(r.id) == "core::ops::range::RangeInclusive";
        matches!(bound.kind(), TyKind::Scalar(ScalarTy::Integer(_))).then_some((bound, inclusive))
    }

    /// Local types with a `Clone` impl.
    pub(crate) fn has_clone(&self, id: TypeDeclId) -> bool {
        self.impls_for(id)
            .any(|imp| self.item_key(imp.impl_trait.id) == "core::clone::Clone")
    }

    /// The trait impls for the type `id`, in order.
    pub(crate) fn impls_for(&self, id: TypeDeclId) -> impl Iterator<Item = &'a TraitImpl> {
        let by_type = self.impls_by_type.get_or_init(|| {
            let mut by_type: HashMap<TypeDeclId, Vec<TraitImplId>> = HashMap::new();
            for imp in &self.k.trait_impls {
                let of = imp.impl_trait.generics.types.iter().next();
                if let Some(TyKind::Adt(r)) = of.map(Ty::kind) {
                    by_type.entry(r.id).or_default().push(imp.def_id);
                }
            }
            by_type
        });
        let k = self.k;
        let impls = by_type.get(&id).into_iter().flatten();
        impls.map(move |imp| &k.trait_impls[*imp])
    }

    /// The methods of the type `id` that are no trait's, in order.
    pub(crate) fn own_methods(&self, id: TypeDeclId) -> &[FunDeclId] {
        let by_type = self.own_methods.get_or_init(|| {
            let mut by_type: HashMap<TypeDeclId, Vec<FunDeclId>> = HashMap::new();
            for d in &self.k.fun_decls {
                if let FunSource::InherentImpl { self_ty } = &d.src
                    && let TyKind::Adt(r) = self_ty.kind()
                {
                    by_type.entry(r.id).or_default().push(d.def_id);
                }
            }
            by_type
        });
        by_type.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The std error `r` is, when both languages can hold it.
    pub(crate) fn std_error(&self, r: &TypeDeclRef) -> Option<StdError> {
        let Adt::Foreign(key) = self.adt(r) else {
            return None;
        };
        Some(match key.as_str() {
            "std::io::error::Error" | "core::io::error::Error" => StdError::Io,
            "core::num::error::ParseIntError" => StdError::ParseInt,
            "core::num::error::TryFromIntError" => StdError::TryFromInt,
            _ => return None,
        })
    }

    /// The constant `c` of the impl `of` names: its own, or the one its
    /// trait gives when it has none.
    pub(crate) fn impl_const(&self, of: &TraitRef, c: AssocConstId) -> Option<GlobalDeclId> {
        let TraitRefKind::TraitImpl(r) = &of.kind else {
            return None;
        };
        let imp = self.k.trait_impls.get(r.id)?;
        let own = imp.consts.get(c).map(|g| g.id);
        let given = || {
            self.k
                .trait_decls
                .get(imp.impl_trait.id)?
                .consts
                .get(c)?
                .default
                .as_ref()
        };
        own.or_else(|| given().map(|g| g.id))
    }

    pub(crate) fn is_arguments(&self, r: &TypeDeclRef) -> bool {
        matches!(self.adt(r), Adt::Foreign(k) if k == "core::fmt::Arguments")
    }

    /// Whether `id` is a struct with a field that is a `fmt::Arguments`, as
    /// `log::Record` is. What those borrow lives for one statement, so such
    /// a struct crosses only as a parameter: BAML has the text, and the
    /// binding builds the struct in its body, for the call.
    pub(crate) fn holds_arguments(&self, id: TypeDeclId) -> bool {
        let lent = self.lent.get_or_init(|| {
            let holds = |d: &&charon_lib::ast::TypeDecl| {
                let TypeDeclKind::Struct(fields) = &d.kind else {
                    return false;
                };
                fields
                    .iter()
                    .any(|f| matches!(f.ty.kind(), TyKind::Adt(r) if self.is_arguments(r)))
            };
            self.k
                .type_decls
                .iter()
                .filter(holds)
                .map(|d| d.def_id)
                .collect()
        });
        lent.contains(&id)
    }

    /// The Rust path of `r` when it is an OS string or path, which BAML
    /// holds as a `string`.
    pub(crate) fn os_text(&self, r: &TypeDeclRef) -> Option<&'static str> {
        let Adt::Foreign(key) = self.adt(r) else {
            return None;
        };
        OS_TEXT
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, path)| *path)
    }

    /// The `T` and `E` of a `Result<T, E>`.
    pub(crate) fn result_args<'t>(&self, t: &'t Ty) -> Option<(&'t Ty, &'t Ty)> {
        let TyKind::Adt(r) = t.kind() else {
            return None;
        };
        let arg = |i| &r.generics.types[TypeVarId::new(i)];
        (self.adt(r) == Adt::Result).then(|| (arg(0), arg(1)))
    }

    /// The parameters of a bound function of signature `sig` whose targets
    /// come back changed; see [`crate::boundary::in_out_params`].
    pub(crate) fn in_out_params(&self, sig: &FunSig) -> Vec<usize> {
        crate::boundary::in_out_params(self, sig, &|r| self.rust_type_ref(r).is_none())
    }

    /// `T` and `E` of the `Result` that the binding of `d`, of signature
    /// `sig`, returns as an error and a value apart and does not throw, and
    /// how the value comes. The new contents of what a binding changes
    /// follow them, and an `async` binding can't throw a handle.
    pub(crate) fn apart<'t>(
        &self,
        d: &FunDecl,
        sig: &'t FunSig,
    ) -> Option<(&'t Ty, &'t Ty, Apart)> {
        let whole = self.result_args(&sig.output).map(|(ok, e)| {
            let value = match ok {
                _ if self.is_unit(ok) => Apart::Unit,
                _ if self.needs_some(ok) => Apart::Nullable,
                _ => Apart::Value,
            };
            (ok, e, value)
        });
        if !self.in_out_params(sig).is_empty() {
            return whole;
        }
        self.own_future(d)?;
        let inner = || self.transposed(&sig.output);
        whole
            .or_else(|| inner().map(|(ok, e)| (ok, e, Apart::Inner)))
            .filter(|(_, e, _)| self.mentions_rust_type(e))
    }

    /// `T` and `E` of an `Option<Result<T, E>>`, which a `rust function`
    /// returns as `T? throws E`.
    pub(crate) fn transposed<'t>(&self, t: &'t Ty) -> Option<(&'t Ty, &'t Ty)> {
        let args = |t: &'t Ty, adt: Adt| match t.kind() {
            TyKind::Adt(r) if self.adt(r) == adt => Some(&r.generics.types),
            _ => None,
        };
        let result = args(t, Adt::Option)?.get(TypeVarId::new(0))?;
        let parts = args(result, Adt::Result)?;
        let (ok, error) = (parts.get(TypeVarId::new(0))?, parts.get(TypeVarId::new(1))?);
        (!self.needs_some(ok)).then_some((ok, error))
    }

    pub(crate) fn is_unit(&self, t: &Ty) -> bool {
        matches!(t.kind(), TyKind::Adt(r) if self.adt(r) == Adt::Unit)
    }

    /// `Option<T>` is `T?` unless `T` can itself be null; then it is `Some<T>?`.
    /// A projection can be null when an impl of its trait makes it so, and
    /// generic code must agree with the code that instantiates it.
    pub(crate) fn needs_some(&self, t: &Ty) -> bool {
        match t.kind() {
            TyKind::TraitType(tref, aid, _) => self
                .nullable_assoc_types
                .get_or_init(|| self.find_nullable_assoc_types())
                .contains(&(tref.trait_decl_ref.id, *aid)),
            // BAML has no references or boxes.
            TyKind::Ref(_, t, _) => self.needs_some(t),
            TyKind::Adt(r) if self.adt(r) == Adt::Box => r
                .generics
                .types
                .iter()
                .next()
                .is_some_and(|t| self.needs_some(t)),
            _ => self.is_option(t) || self.is_unit(t),
        }
    }

    fn find_nullable_assoc_types(&self) -> BTreeSet<(TraitDeclId, AssocTypeId)> {
        let mut out = BTreeSet::new();
        for imp in self.k.trait_impls.iter() {
            for (aid, b) in imp.types.iter_indexed() {
                let v = &b.skip_binder.value;
                if self.is_option(v) || self.is_unit(v) {
                    out.insert((imp.impl_trait.id, aid));
                }
            }
        }
        out
    }

    /// The type a value of `t` has in BAML.
    pub(crate) fn ty(&self, t: &Ty, g: &GenericParams) -> B {
        if let Some(Source::Lazy(item)) = self.iterator(t, g) {
            if let TyKind::Adt(r) = t.kind()
                && matches!(self.adt(r), Adt::Foreign(k) if k.ends_with("::Peekable"))
            {
                return B::Apply("baml.iter.Peekable".into(), vec![item, B::Never]);
            }
            return iterator_ty(item);
        }
        if let Some(Held::Future(output)) = self.future(t, g) {
            return self.future_ty(output);
        }
        match t.kind() {
            TyKind::Scalar(ScalarTy::Bool) => B::Bool,
            TyKind::Scalar(ScalarTy::Char) => B::String,
            TyKind::Scalar(ScalarTy::Integer(i)) if is_big(*i) => B::BigInt,
            TyKind::Scalar(ScalarTy::Integer(_)) => B::Int,
            TyKind::Scalar(ScalarTy::Float(_)) => B::Float,
            TyKind::Ref(_, t, _) | TyKind::RawPtr(t, _) => self.ty(t, g),
            TyKind::Array(t, _, _) | TyKind::Slice(t, _) => B::Array(Box::new(self.ty(t, g))),
            TyKind::Never => B::Never,
            TyKind::TypeVar(v) => {
                let id = crate::iter::var(*v);
                if let Some(t) = self.bound_ty(id, g) {
                    return t;
                }
                B::Named(
                    g.types
                        .get(id)
                        .map(|p| tparam_name(&p.name))
                        .unwrap_or_else(|| format!("T{}", id.index())),
                )
            }
            TyKind::TraitType(tref, aid, _) => self
                .projection(tref, *aid, g)
                .or_else(|| self.bound_item(self.items_of(t)?, g))
                .or_else(|| self.projected_output(t, g))
                .unwrap_or_else(|| self.unknown(t)),
            TyKind::Adt(r) => self.adt_ty(r, g),
            TyKind::FnPtr(sig) => {
                let sig = &sig.skip_binder;
                self.fn_value_ty(sig.inputs.iter(), Some(&sig.output), g)
            }
            TyKind::DynTrait(p) if crate::debug::is_dyn(self, p) => B::String,
            TyKind::DynTrait(p) if crate::any_error::is_dyn(self, p) => {
                self.need(Support::Std);
                B::Named(format!("root.rstd.{}", crate::any_error::CLASS))
            }
            TyKind::DynTrait(p) if crate::threads::is_any(self, p) => B::Unknown,
            TyKind::DynTrait(p) => self
                .dyn_fn_ty(p, g)
                .or_else(|| self.dyn_interface(p))
                .unwrap_or_else(|| self.unknown(t)),
            _ => self.unknown(t),
        }
    }

    fn unknown(&self, t: &Ty) -> B {
        self.hole(format!("type {}", self.ty_str(t)));
        B::Unknown
    }

    fn adt_ty(&self, r: &TypeDeclRef, g: &GenericParams) -> B {
        let arg = |i: usize| &r.generics.types[TypeVarId::new(i)];
        let args = || {
            r.generics
                .types
                .iter()
                .map(|t| self.ty(t, g))
                .collect::<Vec<_>>()
        };
        // A `rust class` is opaque, whatever Rust type it holds, so its type
        // arguments are erased.
        if let Some(name) = self.rust_type_ref(r) {
            if crate::os::handle(self, r.id).is_some() {
                self.need(Support::Os);
            }
            return B::Named(name);
        }
        match self.adt(r) {
            Adt::Unit => B::Null,
            Adt::Tuple => B::Tuple(args()),
            Adt::Box if self.owns(&TyKind::Adt(r.clone()).into_ty()) => {
                self.need(Support::Std);
                B::Apply("root.rstd.Owner".into(), vec![self.ty(arg(0), g)])
            }
            Adt::Box | Adt::Shared => self.ty(arg(0), g),
            Adt::Str | Adt::String => B::String,
            Adt::Vec => B::Array(Box::new(self.ty(arg(0), g))),
            Adt::Option => {
                if self.needs_some(arg(0)) {
                    self.need(crate::cx::Support::Some);
                    B::Optional(Box::new(B::Apply("Some".into(), vec![self.ty(arg(0), g)])))
                } else {
                    B::Optional(Box::new(self.ty(arg(0), g)))
                }
            }
            Adt::Result => {
                self.need(Support::Result);
                B::Union(vec![
                    B::Apply("Ok".into(), vec![self.ty(arg(0), g)]),
                    B::Apply("Err".into(), vec![self.ty(arg(1), g)]),
                ])
            }
            Adt::Cell => {
                self.need(Support::Cell);
                B::Apply("Cell".into(), args())
            }
            // One without a start starts at 0.
            Adt::Range | Adt::RangeTo => {
                self.need(Support::Std);
                range_ty(self.ty(arg(0), g))
            }
            Adt::StdEnum(e) => self.std_enum_ty(e, r, g),
            Adt::RangeFrom => B::Array(Box::new(self.ty(arg(0), g))),
            Adt::Scalar => {
                let field = self.field_tys(r.id).next();
                self.ty(field.expect("a scalar has one field"), g)
            }
            Adt::DataEnum(n) if !r.generics.types.is_empty() => {
                let args = self.local_type_args(r, g);
                let TypeDeclKind::Enum(vs) = &self.k.type_decls[r.id].kind else {
                    unreachable!()
                };
                B::Union(
                    vs.indices()
                        .map(|v| B::Apply(self.variant_class(&n, r.id, v), args.clone()))
                        .collect(),
                )
            }
            Adt::Struct(n) | Adt::UnitEnum(n) | Adt::DataEnum(n) => {
                if r.generics.types.is_empty() {
                    B::Named(n)
                } else {
                    B::Apply(n, self.local_type_args(r, g))
                }
            }
            Adt::Closure => {
                let decl = &self.k.type_decls[r.id];
                let TypeSource::Closure { info } = &decl.src else {
                    unreachable!()
                };
                let sig = &info.signature.skip_binder;
                self.fn_value_ty(sig.inputs.iter(), Some(&sig.output), g)
            }
            Adt::ControlFlow(_) => B::Unknown,
            Adt::Foreign(key) => match foreign_ty(&key) {
                Some(Foreign::Is(t)) => t,
                Some(Foreign::Arg(i)) => self.ty(arg(i), g),
                Some(Foreign::Cell) => {
                    self.need(Support::Cell);
                    B::Apply("Cell".into(), vec![self.ty(arg(0), g)])
                }
                // `null` is the absent value, so it can't be one that is there.
                Some(Foreign::Once) => {
                    self.need(Support::Cell);
                    let mut held = self.ty(arg(0), g);
                    if self.needs_some(arg(0)) {
                        self.need(Support::Some);
                        held = B::Apply("Some".into(), vec![held]);
                    }
                    B::Apply("Cell".into(), vec![B::Optional(Box::new(held))])
                }
                Some(Foreign::Support(name)) => {
                    self.need(Support::Std);
                    B::Named(format!("root.rstd.{name}"))
                }
                Some(Foreign::Generic(name)) => {
                    self.need(Support::Std);
                    let mut args = args();
                    if matches!(name, "BufReader" | "BufWriter" | "Take")
                        && let Some((class, _)) = self.io_class(arg(0))
                    {
                        args[0] = B::Named(format!("root.rstd.{class}"));
                    }
                    B::Apply(format!("root.rstd.{name}"), args)
                }
                Some(mapped @ (Foreign::Thread(name) | Foreign::Tokio(name))) => {
                    self.need(match mapped {
                        Foreign::Thread(_) => Support::Threads,
                        _ => Support::Tokio,
                    });
                    let class = format!("root.rstd.{name}");
                    match args() {
                        args if args.is_empty() => B::Named(class),
                        args => B::Apply(class, args),
                    }
                }
                Some(Foreign::Process(name)) => {
                    self.need(Support::Process);
                    B::Named(format!("root.rstd.{name}"))
                }
                Some(Foreign::Future(name)) => {
                    self.need(Support::Futures);
                    B::Named(format!("root.rstd.{name}"))
                }
                Some(Foreign::Os(name)) => {
                    self.need(Support::Os);
                    B::Named(format!("root.rstd.{name}"))
                }
                Some(Foreign::Map) => {
                    B::Map(Box::new(self.ty(arg(0), g)), Box::new(self.ty(arg(1), g)))
                }
                Some(Foreign::Entries) => B::Array(Box::new(B::Tuple(vec![
                    self.ty(arg(0), g),
                    self.ty(arg(1), g),
                ]))),
                Some(Foreign::Entry) => {
                    self.need(Support::Std);
                    B::Apply(
                        "root.rstd.Entry".into(),
                        vec![self.ty(arg(0), g), self.ty(arg(1), g)],
                    )
                }
                Some(Foreign::Set) => B::Map(Box::new(self.ty(arg(0), g)), Box::new(B::Bool)),
                Some(Foreign::ListOf(i)) => B::Array(Box::new(self.ty(arg(i), g))),
                Some(Foreign::ListsOf(i)) => {
                    B::Array(Box::new(B::Array(Box::new(self.ty(arg(i), g)))))
                }
                Some(Foreign::Enumerate) => B::Array(Box::new(B::Tuple(vec![
                    B::BigInt,
                    element(self.ty(arg(0), g)),
                ]))),
                Some(Foreign::Zip) => B::Array(Box::new(B::Tuple(vec![
                    element(self.ty(arg(0), g)),
                    element(self.ty(arg(1), g)),
                ]))),
                None => match self.adapted_list(r, g) {
                    Some(item) => B::Array(Box::new(item)),
                    None => {
                        self.hole(format!("type {key}"));
                        B::Unknown
                    }
                },
            },
        }
    }

    /// The closure that `f` calls, when a cast of the closure to a `fn`
    /// pointer made `f`.
    pub(crate) fn closure_as_fn(&self, f: FunDeclId) -> Option<TypeDeclId> {
        let name: Vec<&PathElem> = self.k.fun_decls.get(f)?.item_meta.name.elems().collect();
        let (PathElem::Builtin(BuiltinPathElem::ClosureAsFn, _), closure) = name.split_last()?
        else {
            return None;
        };
        let closures = self.closures.get_or_init(|| {
            let all = self.k.type_decls.iter();
            let all = all.filter(|d| matches!(d.src, TypeSource::Closure { .. }));
            let mut by_name = HashMap::new();
            for d in all {
                let name = d.item_meta.name.elems().cloned().collect();
                by_name.entry(name).or_insert(d.def_id);
            }
            by_name
        });
        let closure: Vec<PathElem> = closure.iter().copied().cloned().collect();
        closures.get(&closure).copied()
    }

    pub(crate) fn ret_ty(&self, t: &Ty, g: &GenericParams) -> B {
        if self.is_unit(t) {
            B::Void
        } else {
            self.ty(t, g)
        }
    }

    /// `dyn Fn(A) -> R` is `(A) -> R`.
    fn dyn_fn_ty(&self, p: &DynPredicate, g: &GenericParams) -> Option<B> {
        let params = &p.binder.params;
        let clause = params.trait_clauses.iter().next()?;
        let output = params.trait_type_constraints.iter().next();
        self.fn_trait_ty(
            &clause.trait_.skip_binder,
            output.map(|c| &c.skip_binder.ty),
            g,
        )
    }

    /// `dyn Trait` is the interface a local trait becomes. Only the first
    /// clause of a trait object can be of a trait with methods.
    fn dyn_interface(&self, p: &DynPredicate) -> Option<B> {
        let params = &p.binder.params;
        self.bound(params.trait_clauses.iter().next()?, params)
    }

    /// The one BAML type every argument for the type parameter `id` has: the
    /// function type a `Fn` bound names, or `string` for `AsRef<Path>` and
    /// `Into<PathBuf>`.
    /// [`Self::ty`] has seen to iterators.
    pub(crate) fn bound_ty(&self, id: TypeVarId, g: &GenericParams) -> Option<B> {
        self.bound_fn_ty(id, g)
            .or_else(|| self.is_text(id, g).then_some(B::String))
    }

    /// Whether [`Self::bound_ty`] gives a type, so that calls leave `id` out.
    /// Unlike that, this is right for the parameters of a trait's method too,
    /// where a `Self` in a bound has the number of the method's first one.
    pub(crate) fn is_erased(&self, id: TypeVarId, g: &GenericParams) -> bool {
        self.fn_bound(id, g).is_some()
            || self.is_text(id, g)
            || self.bound_item(id, g).is_some()
            || self.has_named_output(id, g)
    }

    fn is_text(&self, id: TypeVarId, g: &GenericParams) -> bool {
        g.trait_clauses.iter().any(|c| {
            let r = &c.trait_.skip_binder;
            let mut types = r.generics.types.iter().map(Ty::kind);
            let into = match self.item_key(r.id).as_str() {
                "core::convert::AsRef" => false,
                "core::convert::Into" => true,
                _ => return false,
            };
            matches!(types.next(), Some(TyKind::TypeVar(v)) if crate::iter::var(*v) == id)
                && matches!(types.next(), Some(TyKind::Adt(to)) if match self.adt(to) {
                    Adt::Str => !into,
                    Adt::String => into && !self.is_made_here(to),
                    Adt::Foreign(key) => {
                        OS_TEXT.iter().any(|(k, _)| *k == key) && !(into && self.is_made_here(to))
                    }
                    _ => false,
                })
        })
    }

    /// Whether a `From` or `Into` of one of the crates makes a `to`, perhaps
    /// of something that is not text.
    fn is_made_here(&self, to: &TypeDeclRef) -> bool {
        let made = self.made_here.get_or_init(|| {
            let impls = self.k.trait_impls.iter().filter(|i| i.item_meta.is_local);
            let made = impls.filter_map(|i| {
                let mut types = i.impl_trait.generics.types.iter();
                let t = match self.item_key(i.impl_trait.id).as_str() {
                    "core::convert::From" => types.next(),
                    "core::convert::Into" => types.nth(1),
                    _ => None,
                };
                match t?.kind() {
                    TyKind::Adt(r) => Some(r.id),
                    _ => None,
                }
            });
            made.collect()
        });
        made.contains(&to.id)
    }

    /// The `Fn` bound on the type parameter `id`.
    fn fn_bound<'g>(&self, id: TypeVarId, g: &'g GenericParams) -> Option<&'g TraitDeclRef> {
        let mut bounds = g.trait_clauses.iter().map(|c| &c.trait_.skip_binder);
        bounds.find(|r| is_of(r, id) && self.is_fn_trait(r))
    }

    /// `(A) -> R` for a type parameter bounded by `Fn(A) -> R`, which BAML
    /// could not call through a parameter of its own.
    fn bound_fn_ty(&self, id: TypeVarId, g: &GenericParams) -> Option<B> {
        let bound = self.fn_bound(id, g)?;
        let mut outputs = g.trait_type_constraints.iter().map(|c| &c.skip_binder);
        let output = outputs.find(|c| {
            let r = &c.trait_ref.trait_decl_ref;
            is_of(r, id) && self.is_fn_trait(r)
        });
        self.fn_trait_ty(bound, output.map(|c| &c.ty), g)
    }

    fn is_fn_trait(&self, r: &TraitDeclRef) -> bool {
        matches!(
            self.item_key(r.id).as_str(),
            "core::ops::function::Fn"
                | "core::ops::function::FnMut"
                | "core::ops::function::FnOnce"
        )
    }

    fn fn_trait_ty(&self, r: &TraitDeclRef, output: Option<&Ty>, g: &GenericParams) -> Option<B> {
        if !self.is_fn_trait(r) {
            return None;
        }
        let TyKind::Adt(inputs) = r.generics.types.get(TypeVarId::new(1))?.kind() else {
            return None;
        };
        Some(self.fn_value_ty(inputs.generics.types.iter(), output, g))
    }

    /// The type of a function used as a value. It returns the new value of
    /// each `&mut` BAML copies after its result, whether it writes it or not,
    /// as its type does not tell.
    fn fn_value_ty<'t>(
        &self,
        inputs: impl Iterator<Item = &'t Ty> + Clone,
        output: Option<&Ty>,
        g: &GenericParams,
    ) -> B {
        let output = output.map_or(B::Void, |t| self.ret_ty(t, g));
        let given = inputs.clone().map(|t| self.ty(t, g)).collect();
        let mut news = inputs
            .filter(|t| self.copied_target(t).is_some())
            .map(|t| self.ty(t, g))
            .peekable();
        let result = match news.peek() {
            Some(_) => crate::writes::in_out_result(output, news),
            None => output,
        };
        B::Function(given, Box::new(result))
    }

    /// Full path of a callee, resolved through its impl when the impl is known.
    pub(crate) fn callee_key(&self, f: &FnPtr) -> String {
        match &*f.kind {
            FnPtrKind::Fun(id) => self.item_key(*id),
            FnPtrKind::Trait(tref, mid) => {
                if let Some(id) = self.impl_method(tref, *mid) {
                    return self.item_key(id);
                }
                let tid = tref.trait_decl_ref.id;
                let m = self
                    .k
                    .assoc_item_names
                    .get(tid)
                    .map(|n| n.methods[*mid].0.to_string());
                format!("{}::{}", self.item_key(tid), m.unwrap_or_default())
            }
        }
    }

    /// The function a method call through a known impl runs: the impl's
    /// own, or the trait's default.
    fn impl_method(&self, tref: &TraitRef, mid: TraitMethodId) -> Option<FunDeclId> {
        let TraitRefKind::TraitImpl(iref) = &tref.kind else {
            return None;
        };
        if let Some(m) = self.k.trait_impls.get(iref.id)?.methods.get(mid) {
            return Some(m.skip_binder.id);
        }
        let decl = self.k.trait_decls.get(tref.trait_decl_ref.id)?;
        Some(decl.methods.get(mid)?.skip_binder.default.as_ref()?.id)
    }

    /// A local trait's associated type: `T.Name` through a clause, or the
    /// type a non-generic impl binds.
    fn projection(&self, tref: &TraitRef, aid: AssocTypeId, g: &GenericParams) -> Option<B> {
        let tid = tref.trait_decl_ref.id;
        let decl = self.k.trait_decls.get(tid)?;
        if !decl.item_meta.is_local {
            return None;
        }
        let name = decl.types.get(aid)?.skip_binder.name.to_string();
        if let TraitRefKind::TraitImpl(iref) = &tref.kind {
            let imp = self.k.trait_impls.get(iref.id)?;
            if !imp.generics.types.is_empty() {
                return None;
            }
            return Some(self.ty(&imp.types.get(aid)?.skip_binder.value, &imp.generics));
        }
        // Through a clause the projection needs the interface as a bound.
        if !self.is_local_trait(tid) {
            return None;
        }
        // `I: Iterator<Item = <I as Tr>::A>` makes the type of `I` that of
        // its items, which is this projection.
        let key = (tref.clone(), aid);
        if self.projecting.borrow().contains(&key) {
            return None;
        }
        let of = tref.trait_decl_ref.generics.types.get(TypeVarId::new(0))?;
        self.projecting.borrow_mut().push(key);
        let of = self.ty(of, g);
        self.projecting.borrow_mut().pop();
        match of {
            B::Named(t) => Some(B::Named(format!("{t}.{name}"))),
            _ => None,
        }
    }

    /// Whether `id` is a local trait, ported as an interface.
    pub(crate) fn is_local_trait(&self, id: TraitDeclId) -> bool {
        self.k
            .trait_decls
            .get(id)
            .is_some_and(|d| d.item_meta.is_local && !d.is_auto)
    }

    /// The trait of `std::io` that `id` is, when the support code has its
    /// interface.
    pub(crate) fn io_trait(&self, id: TraitDeclId) -> Option<&'static IoTrait> {
        let key = self.item_key(id);
        let (path, name) = key.rsplit_once("::")?;
        let mut segments = path.split("::");
        let is_io = matches!(segments.next(), Some("std" | "core" | "alloc"))
            && segments.next() == Some("io");
        is_io.then(|| IO_TRAITS.iter().find(|t| t.name == name))?
    }

    /// The class of `rstd` a reader or writer of type `t` has to be where BAML
    /// wants a concrete type that implements the interface, with the function
    /// that makes one, when the BAML type of `t` is not such a type.
    pub(crate) fn io_class(&self, t: &Ty) -> Option<(&'static str, &'static str)> {
        if is_byte_slice(t) {
            return Some(("SliceReader", "slice_reader"));
        }
        let held = match t.kind() {
            TyKind::Ref(_, t, _) => t,
            TyKind::Adt(r) if self.adt(r) == Adt::Box => r.generics.types.iter().next()?,
            _ => t,
        };
        let TyKind::DynTrait(p) = held.kind() else {
            return None;
        };
        let of = p.binder.params.trait_clauses.iter().next()?;
        match self.io_trait(of.trait_.skip_binder.id)?.name {
            "Read" => Some(("AnyRead", "any_read")),
            "Write" => Some(("AnyWrite", "any_write")),
            _ => None,
        }
    }

    /// Whether calls through a clause on `id` dispatch on a BAML interface.
    pub(crate) fn is_interface(&self, id: TraitDeclId) -> bool {
        self.is_local_trait(id) || self.io_trait(id).is_some()
    }

    /// The interface a trait clause on `g` names, as a bound: arguments
    /// after `Self`, then associated type constraints on the clause.
    pub(crate) fn bound(&self, clause: &TraitParam, g: &GenericParams) -> Option<B> {
        self.bound_pinned(clause, g, |kind| {
            matches!(kind, TraitRefKind::Clause(DeBruijnVar::Free(id) | DeBruijnVar::Bound(_, id), _)
                if *id == clause.clause_id)
        })
    }

    /// `clause` as a bound, with `g`'s associated-type constraints on the
    /// trait refs `pins` accepts as its bindings.
    pub(crate) fn bound_pinned(
        &self,
        clause: &TraitParam,
        g: &GenericParams,
        pins: impl Fn(&TraitRefKind) -> bool,
    ) -> Option<B> {
        let tref = &clause.trait_.skip_binder;
        if !self.is_interface(tref.id) {
            return None;
        }
        let decl = &self.k.trait_decls[tref.id];
        let mut args: Vec<B> = tref
            .generics
            .types
            .iter()
            .skip(1)
            .map(|t| self.ty(t, g))
            .collect();
        for c in &g.trait_type_constraints {
            let c = &c.skip_binder;
            if pins(&c.trait_ref.kind)
                && let Some(assoc) = decl.types.get(c.type_id)
            {
                args.push(B::Assoc(
                    assoc.skip_binder.name.to_string(),
                    Box::new(self.ty(&c.ty, g)),
                ));
            }
        }
        let name = self.trait_ref_name(tref.id);
        Some(if args.is_empty() {
            B::Named(name)
        } else {
            B::Apply(name, args)
        })
    }

    pub(crate) fn trait_ref_name(&self, id: TraitDeclId) -> String {
        if let Some(t) = self.io_trait(id) {
            self.need(Support::Std);
            return format!("root.rstd.{}", t.name);
        }
        Self::qualify(&self.ns_of(id), &self.trait_name(id))
    }

    /// The type parameters of `g`, bounded by the local traits their clauses name.
    pub(crate) fn type_params(&self, g: &GenericParams) -> Vec<baml_codegen::TypeParam> {
        g.types
            .iter_enumerated()
            .map(|(id, p)| {
                let bounds = g
                    .trait_clauses
                    .iter()
                    .filter(|c| {
                        matches!(
                            c.trait_.skip_binder.generics.types.get(TypeVarId::new(0)).map(Ty::kind),
                            Some(TyKind::TypeVar(DeBruijnVar::Free(v) | DeBruijnVar::Bound(_, v))) if *v == id
                        )
                    })
                    .filter_map(|c| self.bound(c, g))
                    .collect();
                baml_codegen::TypeParam {
                    name: tparam_name(&p.name),
                    bounds,
                }
            })
            .collect()
    }

    /// The type parameters of a class: one for each of the Rust type's.
    pub(crate) fn class_type_params(&self, g: &GenericParams) -> Vec<baml_codegen::TypeParam> {
        g.types
            .indices()
            .zip(self.type_params(g))
            .map(|(id, p)| self.item_param(id, g).unwrap_or(p))
            .collect()
    }

    /// The type parameters of a function from the `skip`th on, without those
    /// its bounds make one BAML type.
    pub(crate) fn fn_type_params(
        &self,
        g: &GenericParams,
        skip: usize,
    ) -> Vec<baml_codegen::TypeParam> {
        g.types
            .indices()
            .zip(self.type_params(g))
            .skip(skip)
            .filter_map(|(id, p)| {
                let items = self.item_param(id, g);
                items.or_else(|| (!self.is_erased(id, g)).then_some(p))
            })
            .collect()
    }

    /// The local function a call resolves to, if any.
    pub(crate) fn local_callee(&self, f: &FnPtr) -> Option<FunDeclId> {
        let id = match &*f.kind {
            FnPtrKind::Fun(id) => *id,
            FnPtrKind::Trait(tref, mid) => self.impl_method(tref, *mid)?,
        };
        self.k.fun_decls.get(id)?.item_meta.is_local.then_some(id)
    }

    /// The `From::from` that a `?` on a `Result` converts the error with, given
    /// its `FromResidual::from_residual`.
    pub(crate) fn residual_conversion(&self, f: &FnPtr) -> Option<FnPtr> {
        if crate::names::std_key(self, f) != "FromResidual for Result::from_residual" {
            return None;
        }
        self.inner_from(f)
    }

    /// The `From::from` that `f` is, when it is the `into` every type with one
    /// has, and the crate's own or that of a type for itself.
    pub(crate) fn conversion_in_into(&self, f: &FnPtr) -> Option<FnPtr> {
        if crate::names::std_key(self, f) != "Into for T::into" {
            return None;
        }
        self.inner_from(f).filter(|from| {
            self.local_callee(from).is_some()
                || crate::names::std_key(self, from) == "From for T::from"
        })
    }

    /// The local `from_iter` that `f`, an `Iterator::collect`, makes its
    /// result with.
    pub(crate) fn collector(&self, f: &FnPtr) -> Option<FnPtr> {
        if !matches!(
            crate::names::std_key(self, f).rsplit_once("::")?,
            (of, "collect") if of == "Iterator" || of.starts_with("Iterator for ")
        ) {
            return None;
        }
        let mut given = f.generics.trait_refs.iter().map(|t| &t.0.skip_binder);
        let imp = given.find_map(|t| match &t.kind {
            TraitRefKind::TraitImpl(of)
                if self.item_key(t.trait_decl_ref.id)
                    == "core::iter::traits::collect::FromIterator" =>
            {
                self.k.trait_impls.get(of.id)
            }
            _ => None,
        })?;
        let id = imp.methods.get(TraitMethodId::ZERO)?.skip_binder.id;
        // Only the iterator's type can be generic, which is none in BAML.
        (imp.item_meta.is_local && self.k.fun_decls[id].generics.types.len() == 1)
            .then(|| FnPtr::new(FnPtrKind::Fun(id), GenericArgs::empty()))
    }

    /// The method of the `From` impl that the std method `f` relies on.
    fn inner_from(&self, f: &FnPtr) -> Option<FnPtr> {
        // The arguments of the impl, which a direct call of its method takes.
        let generics = match &*f.kind {
            FnPtrKind::Fun(_) => &f.generics,
            FnPtrKind::Trait(tref, _) => match &tref.kind {
                TraitRefKind::TraitImpl(iref) => &iref.generics,
                _ => return None,
            },
        };
        let from = generics
            .trait_refs
            .iter()
            .map(|t| &t.0.skip_binder)
            .find(|t| self.item_key(t.trait_decl_ref.id) == "core::convert::From")?;
        Some(FnPtr::new(
            FnPtrKind::Trait(from.clone(), TraitMethodId::ZERO),
            GenericArgs::empty(),
        ))
    }

    /// Whether `id` is the `fmt` of a `Display` impl (`Some(false)`) or a
    /// `Debug` impl (`Some(true)`).
    pub(crate) fn fmt_method(&self, id: FunDeclId) -> Option<bool> {
        let FunSource::TraitImpl { trait_ref, .. } = &self.k.fun_decls.get(id)?.src else {
            return None;
        };
        match self.item_key(trait_ref.id).as_str() {
            "core::fmt::Display" => Some(false),
            "core::fmt::Debug" => Some(true),
            _ => None,
        }
    }

    /// For a method of a local impl of a std trait that a BAML operation
    /// stands for, the `Trait::method` key to map it with.
    pub(crate) fn builtin_trait_method(&self, id: FunDeclId) -> Option<String> {
        let imp = self.impl_of(id)?;
        let of = &self.k.trait_impls.get(imp)?.impl_trait;
        let t = self.short(of.id);
        // BAML's `==` on two handles tells whether they are one handle:
        // the `eq` of their type, which stays in Rust, compares them.
        let of_handle = matches!(of.generics.types.iter().next().map(Ty::kind),
            Some(TyKind::Adt(r)) if self.rust_type_ref(r).is_some());
        if of_handle && t == "PartialEq" {
            return None;
        }
        let builtin = self.is_builtin_impl(imp) && !self.clones_by_parts(id);
        builtin.then(|| format!("{t}::{}", self.short(id)))
    }

    /// The namespace a local item is declared in: its crate and modules.
    pub(crate) fn ns_of(&self, id: impl Into<ItemId>) -> Vec<String> {
        let id = id.into();
        if crate::os::handle(self, id).is_some() {
            return vec!["rstd".to_owned()];
        }
        if !self.namespaced() {
            return vec![];
        }
        // A constructor (`a::E::V` of a variant) lives with its type, not in
        // a namespace named like the type.
        if let ItemId::Fun(f) = id
            && let Some(d) = self.k.fun_decls.get(f)
            && matches!(d.src, FunSource::AdtConstructor)
            && let TyKind::Adt(r) = d.signature.output.kind()
            && self.k.type_decls.get(r.id).is_some()
        {
            return self.ns_of(r.id);
        }
        let n = self.k.item_name(id);
        let mut out = vec![];
        let elems: Vec<&PathElem> = n.elems().collect();
        for e in &elems[..elems.len().saturating_sub(1)] {
            let PathElem::Ident(s, d) = e else { break };
            let mut seg = s.to_string();
            if !d.is_zero() {
                seg = format!("{seg}_{}", d.index());
            }
            out.push(Self::namespace(&seg, out.is_empty()));
        }
        out
    }

    /// The namespace of the crate or module `name`; `top` says it is a crate.
    pub(crate) fn namespace(name: &str, top: bool) -> String {
        let mut out = names::with_underscores(name);
        // A folder with such a name adds no namespace.
        if out.starts_with('_') {
            out = format!("u{out}");
        }
        let position = if top {
            names::Position::TopLevelNamespace
        } else {
            names::Position::NestedNamespace
        };
        if names::why_refused(&out, position).is_some() {
            out.push('_');
        }
        out
    }

    /// `name` declared in `ns`, as code anywhere refers to it.
    pub(crate) fn qualify(ns: &[String], name: &str) -> String {
        if ns.is_empty() {
            name.to_string()
        } else {
            format!("root.{}.{name}", ns.join("."))
        }
    }

    /// The name code uses for a local type.
    pub(crate) fn type_ref(&self, id: TypeDeclId) -> String {
        Self::qualify(&self.ns_of(id), &self.type_name(id))
    }

    /// The name code uses for a local function.
    /// What the port of `id` returns after its result: what BAML has to keep
    /// next to a value that says all of it in Rust.
    pub(crate) fn companions(&self, id: FunDeclId) -> Vec<B> {
        if self.returns_flag(id) {
            vec![B::Bool]
        } else if self.gives_part(id) {
            let d = &self.k.fun_decls[id];
            vec![self.ty(&d.signature.output, &d.generics), B::Int]
        } else {
            vec![]
        }
    }

    pub(crate) fn fn_ref(&self, id: FunDeclId) -> String {
        Self::qualify(&self.ns_of(id), &self.fn_name(id))
    }

    /// The BAML name of a local function: `Type_method` for methods.
    pub(crate) fn fn_name(&self, id: FunDeclId) -> String {
        if let FunSource::GlobalInitializer(g) = &self.k.fun_decls[id].src {
            return format!("{}_init", self.global_name(g.id).to_lowercase());
        }
        self.names()
            .get(&ItemId::Fun(id))
            .cloned()
            .unwrap_or_else(|| self.base_fn_name(id).0)
    }

    /// The BAML name of a local type.
    pub(crate) fn type_name(&self, id: TypeDeclId) -> String {
        self.type_names()
            .get(&ItemId::Type(id))
            .cloned()
            .unwrap_or_else(|| self.short(id))
    }

    /// The BAML name of a local trait's interface.
    pub(crate) fn trait_name(&self, id: TraitDeclId) -> String {
        self.type_names()
            .get(&ItemId::TraitDecl(id))
            .cloned()
            .unwrap_or_else(|| self.short(id))
    }

    /// The BAML name of a global's `const`.
    /// See [`crate::statics::changing`].
    pub(crate) fn changing_statics(&self) -> &BTreeSet<GlobalDeclId> {
        self.changing_statics
            .get_or_init(|| crate::statics::changing(self))
    }

    pub(crate) fn global_name(&self, id: GlobalDeclId) -> String {
        self.names()
            .get(&ItemId::Global(id))
            .cloned()
            .unwrap_or_else(|| self.short(id).to_uppercase())
    }

    /// Names for every local function and global. Items whose natural name
    /// collides in one namespace (`From<A> for X` and `From<B> for X`, two
    /// types' `ZERO`) are told apart by what distinguishes them in Rust, and
    /// by declaration order when nothing does, so a port names them the same
    /// way every time.
    fn names(&self) -> &BTreeMap<ItemId, String> {
        &self.value_scope().names
    }

    /// The scope of [`Self::names`]. The groups of the functions there were
    /// when it was last made are kept, as far as the names of types and a
    /// function's own declaration decide them.
    fn value_scope(&self) -> &Scope {
        self.value_names.get_or_init(|| {
            // A function's name is built from those of types.
            self.type_scope();
            let names = &mut *self.facts.names();
            let slots = self.k.fun_decls.slot_count();
            if let Some(known) = &names.values
                && names.values_hold
                && names.fun_slots == slots
            {
                return Arc::clone(known);
            }
            let seen = match names.values {
                Some(_) => names.fun_slots,
                None => 0,
            };
            let mut made = names.values.take().unwrap_or_default();
            let scope = Arc::make_mut(&mut made);
            let renamed = std::mem::take(&mut names.renamed);
            let renamed = renamed.iter().filter_map(|id| names.named_for.get(id));
            let moving: BTreeSet<FunDeclId> =
                renamed.flatten().chain(&names.unsettled).copied().collect();
            // The namespaces whose groups are others than they were.
            let mut regrouped: BTreeSet<Vec<String>> = BTreeSet::new();
            for f in moving {
                let (key, _) = self.fn_group(&self.k.fun_decls[f]);
                let was = names.groups.get_mut(&f).expect("its group was kept");
                if key != *was {
                    regrouped.extend([was.0.clone(), key.0.clone()]);
                    scope.remove(was, ItemId::Fun(f));
                    scope.add(key.clone(), ItemId::Fun(f));
                    *was = key;
                }
            }
            for d in self.k.fun_decls.iter() {
                if d.def_id.index() >= seen
                    && d.item_meta.is_local
                    && !matches!(d.src, FunSource::GlobalInitializer(..))
                {
                    let (key, basis) = self.fn_group(d);
                    if !basis.settled {
                        names.unsettled.push(d.def_id);
                    }
                    if !basis.settled || !basis.named.is_empty() {
                        names.groups.insert(d.def_id, key.clone());
                    }
                    for named in basis.named {
                        names.named_for.entry(named).or_default().push(d.def_id);
                    }
                    if seen > 0 {
                        regrouped.insert(key.0.clone());
                    }
                    scope.add(key, ItemId::Fun(d.def_id));
                }
            }
            if seen == 0 {
                // Foreign globals too: one the port declares by name needs a
                // unique one.
                for g in self.k.global_decls.iter() {
                    let key = (self.ns_of(g.def_id), self.short(g.def_id).to_uppercase());
                    scope.add(key, ItemId::Global(g.def_id));
                }
                (scope.names, scope.given) = self.unique(&scope.groups, scope.groups.iter());
            }
            // The names of a namespace depend on its groups alone.
            for ns in regrouped {
                let from = (ns, String::new());
                let within = |key: &GroupKey| key.0 == from.0;
                let groups = scope.groups.range(&from..);
                let groups = groups.take_while(|(key, _)| within(key));
                let (new, given) = self.unique(&scope.groups, groups);
                let old = scope.given.range(&from..).take_while(|key| within(key));
                let old: Vec<GroupKey> = old.cloned().collect();
                for key in &old {
                    scope.given.remove(key);
                }
                scope.names.extend(new);
                scope.given.extend(given);
            }
            debug_assert_eq!(
                (scope.names.clone(), scope.given.clone()),
                self.unique(&scope.groups, scope.groups.iter())
            );
            names.values = Some(Arc::clone(&made));
            names.fun_slots = slots;
            names.values_hold = true;
            made
        })
    }

    /// The group of the function `d` in the scope of values, and what
    /// decides it.
    fn fn_group(&self, d: &FunDecl) -> (GroupKey, NameBasis) {
        let (mut name, settled) = self.base_fn_name(d.def_id);
        if let Some(types) = self.copies.get(&d.def_id)
            && !types.is_empty()
        {
            name = format!("{name}__{types}");
        }
        ((self.ns_of(d.def_id), name), settled)
    }

    /// Names in the type scope, which types and interfaces share. Function
    /// names are built from these, so they are settled first.
    fn type_names(&self) -> &BTreeMap<ItemId, String> {
        &self.type_scope().names
    }

    /// The scope of [`Self::type_names`]: the one there was, while there is
    /// no new type.
    fn type_scope(&self) -> &Scope {
        self.type_names.get_or_init(|| {
            let names = &mut *self.facts.names();
            let slots = self.k.type_decls.slot_count();
            if let Some(known) = &names.types
                && names.type_slots == slots
            {
                return Arc::clone(known);
            }
            let seen = match names.types {
                Some(_) => names.type_slots,
                None => 0,
            };
            let mut made = names.types.take().unwrap_or_default();
            let scope = Arc::make_mut(&mut made);
            for d in self.k.type_decls.iter() {
                if d.def_id.index() >= seen
                    && d.item_meta.is_local
                    && !matches!(d.src, TypeSource::VTable { .. })
                {
                    let key = (self.ns_of(d.def_id), self.short(d.def_id));
                    scope.add(key, ItemId::Type(d.def_id));
                }
            }
            if seen == 0 {
                for d in self.k.trait_decls.iter() {
                    if d.item_meta.is_local {
                        let key = (self.ns_of(d.def_id), self.short(d.def_id));
                        scope.add(key, ItemId::TraitDecl(d.def_id));
                    }
                }
            }
            let (new, given) = self.unique(&scope.groups, scope.groups.iter());
            // The groups of functions were made with the names there were.
            let renamed = scope.names.iter();
            let renamed = renamed.filter(|(id, name)| new.get(id) != Some(name));
            names.renamed.extend(renamed.map(|(id, _)| *id));
            (scope.names, scope.given) = (new, given);
            names.types = Some(Arc::clone(&made));
            names.type_slots = slots;
            made
        })
    }

    /// One name per item of the groups `of`, which are all those of
    /// `groups` in the namespaces they are in: a group's natural name when
    /// it is alone in its namespace, otherwise that name extended until it
    /// is free. Gives the names of the items that are not alone too, with
    /// their namespaces.
    fn unique<'g>(
        &self,
        groups: &BTreeMap<GroupKey, Vec<ItemId>>,
        of: impl Iterator<Item = (&'g GroupKey, &'g Vec<ItemId>)>,
    ) -> (BTreeMap<ItemId, String>, BTreeSet<GroupKey>) {
        let alone = |key: &GroupKey| groups.get(key).is_some_and(|ids| ids.len() == 1);
        let mut given: BTreeSet<GroupKey> = BTreeSet::new();
        let mut out = BTreeMap::new();
        // How far the numbers of each name have got.
        let mut numbers: HashMap<GroupKey, usize> = HashMap::new();
        for ((ns, base), ids) in of {
            if let [id] = ids.as_slice() {
                out.insert(*id, base.clone());
                continue;
            }
            for id in ids {
                let mut name = match self.distinguisher(*id) {
                    Some(d) => format!("{base}_{d}"),
                    None => base.clone(),
                };
                if let ItemId::Global(_) = id {
                    name = name.to_uppercase();
                }
                let n = numbers.entry((ns.clone(), name.clone())).or_insert(1);
                let mut candidate = (ns.clone(), name.clone());
                if *n > 1 {
                    *n += 1;
                    candidate.1 = format!("{name}_{n}");
                }
                while alone(&candidate) || !given.insert(candidate.clone()) {
                    *n += 1;
                    candidate.1 = format!("{name}_{n}");
                }
                out.insert(*id, candidate.1);
            }
        }
        (out, given)
    }

    /// What tells an item apart from others of its name: a trait impl's
    /// trait arguments, or the type an associated item belongs to.
    fn distinguisher(&self, id: ItemId) -> Option<String> {
        if let ItemId::Fun(f) = id
            && let FunSource::TraitImpl { impl_ref, .. } = &self.k.fun_decls[f].src
        {
            let imp = &self.k.trait_impls[impl_ref.id];
            let args: Vec<String> = imp
                .impl_trait
                .generics
                .types
                .iter()
                .skip(1)
                .map(|t| ident(&self.quiet(|| self.ty(t, &imp.generics).to_string())))
                .collect();
            if !args.is_empty() {
                return Some(args.join("_"));
            }
        }
        let key = crate::names::name_key(self, self.k.item_name(id));
        let owner = key.rsplit_once("::").map(|(owner, _)| owner)?;
        Some(ident(owner))
    }

    /// The name of the function `id` before it is told from others of that
    /// name, and what decides it.
    fn base_fn_name(&self, id: FunDeclId) -> (String, NameBasis) {
        let d = &self.k.fun_decls[id];
        let short = self.short(id);
        let named = RefCell::new(vec![]);
        let type_name = |id: TypeDeclId| {
            named.borrow_mut().push(ItemId::Type(id));
            self.type_name(id)
        };
        let trait_name = |id: TraitDeclId| {
            named.borrow_mut().push(ItemId::TraitDecl(id));
            self.trait_name(id)
        };
        let owner = |t: Option<&Ty>| match t.map(charon_lib::ast::Ty::kind) {
            Some(TyKind::Adt(r)) => type_name(r.id),
            _ => "Self".into(),
        };
        let mut settled = true;
        let name = match &d.src {
            FunSource::InherentImpl { self_ty } => format!("{}_{short}", owner(Some(self_ty))),
            FunSource::TraitImpl {
                impl_ref,
                trait_ref,
                ..
            } => {
                let imp = &self.k.trait_impls[impl_ref.id];
                let self_ty = imp.impl_trait.generics.types.iter().next();
                let owner = match self_ty.map(Ty::kind) {
                    Some(TyKind::Adt(r)) if r.builtin.is_none() => type_name(r.id),
                    Some(_) => {
                        settled = false;
                        ident(&self.quiet(|| self.ty(self_ty.unwrap(), &imp.generics).to_string()))
                    }
                    None => "Self".into(),
                };
                format!("{owner}_{}_{short}", trait_name(trait_ref.id))
            }
            FunSource::TraitDefault { trait_ref, .. } => {
                format!("{}_{short}", trait_name(trait_ref.id))
            }
            // A constructor named as a value (`.map(StateID)`).
            FunSource::AdtConstructor => match d.signature.output.kind() {
                TyKind::Adt(r)
                    if matches!(
                        self.k.type_decls.get(r.id).map(|t| &t.kind),
                        Some(TypeDeclKind::Enum(_))
                    ) =>
                {
                    format!("{}_{short}_ctor", type_name(r.id))
                }
                _ => format!("{short}_ctor"),
            },
            _ => short,
        };
        let named = named.into_inner();
        (name, NameBasis { named, settled })
    }
}

/// What decides the name of a function besides its declaration.
struct NameBasis {
    /// The types and traits whose names it has.
    named: Vec<ItemId>,
    /// Whether nothing else does.
    settled: bool,
}

pub(crate) fn positional_or_named(f: &Field, id: FieldId) -> String {
    if f.is_positional || f.name.is_empty() {
        format!("_{}", id.index())
    } else {
        f.name.clone()
    }
}

/// A type parameter's BAML name: `Self` is reserved for interfaces.
pub(crate) fn tparam_name(name: &str) -> String {
    // `Ok` and the like are classes of the support code.
    if matches!(name, "Self" | "Ok" | "Err" | "Some") {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

/// `text` as an identifier fragment, for names derived from types.
fn ident(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            c if c.is_ascii_alphanumeric() || c == '_' => out.push(c),
            '[' => out.push_str("_array"),
            '?' => out.push_str("_opt"),
            _ => {
                if !out.ends_with('_') {
                    out.push('_');
                }
            }
        }
    }
    out.trim_end_matches('_').to_string()
}

/// Whether a trait method's first parameter is its receiver: `Self`, or a
/// reference or `Box` to it.
pub(crate) fn takes_self(sig: &charon_lib::ast::FunSig) -> bool {
    fn is_self(t: &Ty) -> bool {
        match t.kind() {
            TyKind::TypeVar(DeBruijnVar::Free(id)) => id.index() == 0,
            TyKind::Ref(_, t, _) => is_self(t),
            TyKind::Adt(r) if r.builtin == Some(BuiltinAdt::Box) => {
                r.generics.types.iter().next().is_some_and(is_self)
            }
            _ => false,
        }
    }
    sig.inputs.first().is_some_and(is_self)
}

/// The names BAML can infer from an argument of type `t`: those not only
/// under a union, which inference does not look through.
pub(crate) fn inferable_vars(t: &B, out: &mut std::collections::BTreeSet<String>) {
    match t {
        B::Named(n) => {
            out.insert(n.clone());
        }
        B::Union(_) => {}
        B::Apply(_, ts) | B::Tuple(ts) => ts.iter().for_each(|t| inferable_vars(t, out)),
        B::Array(t) | B::Optional(t) => inferable_vars(t, out),
        B::Map(k, v) => {
            inferable_vars(k, out);
            inferable_vars(v, out);
        }
        B::Function(ps, r) => {
            for t in ps {
                inferable_vars(t, out);
            }
            inferable_vars(r, out);
        }
        _ => {}
    }
}

/// Whether the bound `r` is on the type parameter `id`.
pub(crate) fn is_of(r: &TraitDeclRef, id: TypeVarId) -> bool {
    let of = r.generics.types.iter().next();
    of.is_some_and(|t| matches!(t.kind(), TyKind::TypeVar(v) if crate::iter::var(*v) == id))
}
