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
