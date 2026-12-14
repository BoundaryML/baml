//! Firewall queries — the public way to read one item.
//!
//! `file_semantic_index` is `no_eq`: it re-runs on every edit to the file and
//! always reports "changed". Anything that reads the `ItemTree` through it
//! therefore re-runs on every keystroke, however unrelated the edit. These
//! queries are the firewall: they re-run cheaply, but their *results* are
//! compared with `PartialEq`, so a downstream query only re-runs when the item
//! it actually depends on changed.
//!
//! That only works if the result is span-free. Salsa treats equal results as
//! unchanged, so downstream queries may keep results derived from the old
//! value. Ignoring spans in equality would leave those consumers with stale
//! locations after a whitespace-only edit. Hence every item is split in two:
//!
//! - `*_data` — semantic, span-free, uses [`TypeRef`](crate::type_ref::TypeRef).
//!   This is what type checking reads.
//! - `*_source_map` — spans only. This is what diagnostics and the IDE read.
//!
//! The `ItemTree` itself may keep its spans: it lives behind the `no_eq` index,
//! which is overwritten wholesale on every revision, so its spans are always
//! fresh. It is memoized *results* that must be span-free.
//!
//! Each query takes a `*Loc` and nothing else — the file is inside the `Loc`, so
//! callers never thread a `SourceFile` through to reach an item.
//!
//! One submodule per item kind, mirroring `item_tree`.

/// Declares one item kind's firewall pair: `$data_fn` keeps the semantic half
/// of the module's `lower(db, item)` and `$map_fn` keeps the spans.
///
/// Each query calls `lower` and keeps one half, so `lower` runs once per query
/// — not a single shared pass. It is deterministic, so the `TypeRefId`s the
/// data half hands out validly index the source map's arena. The split into two
/// queries is purely about what each one lets downstream depend on.
macro_rules! firewall_queries {
    ($what:literal: $loc:ident => $data_fn:ident -> $data:ty, $map_fn:ident -> $map:ty) => {
        #[doc = concat!("Semantic data for ", $what, ". Span-free — see the module docs.")]
        #[salsa::tracked(returns(ref))]
        pub fn $data_fn<'db>(db: &'db dyn crate::Db, item: $loc<'db>) -> $data {
            lower(db, item).0
        }

        #[doc = concat!(
                    "Spans for ", $what, ". Kept separate from [`", stringify!($data_fn),
                    "`] so that a whitespace-only edit invalidates this but not the semantic data."
                )]
        #[salsa::tracked(returns(ref))]
        pub fn $map_fn<'db>(db: &'db dyn crate::Db, item: $loc<'db>) -> $map {
            lower(db, item).1
        }
    };
}

mod classes;
mod common;
mod enumeration;
mod enums;
mod functions;
mod impls;
mod interfaces;
mod lets;
mod scopes;
mod type_aliases;

pub use classes::*;
pub use common::*;
pub use enumeration::*;
pub use enums::*;
pub use functions::*;
pub use impls::*;
pub use interfaces::*;
pub use lets::*;
pub use scopes::*;
pub use type_aliases::*;
