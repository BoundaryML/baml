//! Types that can now be used in multiple languages
//! Attributes "don't exist"
//! Union / Optional / Null invariance guaranteed

pub use baml_type::json_tags;
mod errors;
mod generator_fields;
mod interface_methods;
mod naming;
mod native;
mod output_writer;
mod projections;
mod ref_collisions;
mod routing;
mod skip_warning;
mod string_literal;
mod symbols;
mod ty;
mod type_queries;
mod union_names;
mod union_order;
pub use baml_base::dependency_root_segments;
pub use baml_type::ClassCrossing;
pub use errors::*;
pub use generator_fields::*;
pub use interface_methods::*;
pub use naming::{Candidate, Case, allocate_distinct, allocate_one};
pub use native::{
    FnKind, NClass, NEnum, NFn, NFunction, NThrows, NTy, NUnion, NativeCaps, NativePlan,
    describe_name,
};
pub use output_writer::*;
pub use projections::*;
pub use ref_collisions::{
    BUILTIN_REF_NAMES, RefCollisionTarget, RefNameCollision, format_ref_collisions,
    validate_ref_collisions,
};
pub use routing::{RuntimeImport, namespace_segments};
pub use skip_warning::SkipWarning;
pub use string_literal::quoted_string;
pub use symbols::*;
pub use ty::*;
pub use type_queries::{is_nullable, public_interface_tokens};
pub use union_names::{
    MAX_NAMED_MEMBERS, NAMED_MEMBERS_OF_A_LONG_UNION, UnionMember, UnionNamer, UnionShape, Words,
    name_unions,
};
pub use union_order::{Describe, LiteralKey};

/// Macro to define an askama template function with less boilerplate.
///
/// Supports arbitrary parameters. Reference parameters (`&Type`) automatically
/// get a lifetime in the template struct, while copy/owned types are passed as-is.
///
/// Usage:
/// ```ignore
/// render_fn! {
///     /// ```askama
///     /// Hello, {{name}} from {{namespace}}!
///     /// ```
///     pub fn greet(name: &String, namespace: &Namespace) -> String;
/// }
/// ```
#[macro_export]
macro_rules! render_fn {
    // Entry point
    (
        $(#[$doc:meta])*
        $vis:vis fn $fn_name:ident($($params:tt)*) -> String;
    ) => {
        $crate::render_fn!(@parse
            doc_attrs = [$(#[$doc])*],
            vis = [$vis],
            fn_name = [$fn_name],
            fn_params = [],
            struct_fields = [],
            init_fields = [],
            rest = [$($params)*],
        );
    };

    // Reference parameter (handles optional trailing comma/more params)
    (@parse
        doc_attrs = [$(#[$doc:meta])*],
        vis = [$vis:vis],
        fn_name = [$fn_name:ident],
        fn_params = [$($fn_params:tt)*],
        struct_fields = [$($struct_fields:tt)*],
        init_fields = [$($init_fields:tt)*],
        rest = [$param:ident: &$ty:ty $(, $($rest:tt)*)?],
    ) => {
        $crate::render_fn!(@parse
            doc_attrs = [$(#[$doc])*],
            vis = [$vis],
            fn_name = [$fn_name],
            fn_params = [$($fn_params)* $param: &$ty,],
            struct_fields = [$($struct_fields)* $param: &'a $ty,],
            init_fields = [$($init_fields)* $param,],
            rest = [$($($rest)*)?],
        );
    };

    // Non-reference parameter (handles optional trailing comma/more params)
    (@parse
        doc_attrs = [$(#[$doc:meta])*],
        vis = [$vis:vis],
        fn_name = [$fn_name:ident],
        fn_params = [$($fn_params:tt)*],
        struct_fields = [$($struct_fields:tt)*],
        init_fields = [$($init_fields:tt)*],
        rest = [$param:ident: $ty:ty $(, $($rest:tt)*)?],
    ) => {
        $crate::render_fn!(@parse
            doc_attrs = [$(#[$doc])*],
            vis = [$vis],
            fn_name = [$fn_name],
            fn_params = [$($fn_params)* $param: $ty,],
            struct_fields = [$($struct_fields)* $param: $ty,],
            init_fields = [$($init_fields)* $param,],
            rest = [$($($rest)*)?],
        );
    };

    // Done: generate the function
    (@parse
        doc_attrs = [$(#[$doc:meta])*],
        vis = [$vis:vis],
        fn_name = [$fn_name:ident],
        fn_params = [$($fn_params:tt)*],
        struct_fields = [$($struct_fields:tt)*],
        init_fields = [$($init_fields:tt)*],
        rest = [],
    ) => {
        $vis fn $fn_name($($fn_params)*) -> String {
            $(#[$doc])*
            #[derive(askama::Template)]
            #[template(in_doc = true, ext = "txt")]
            struct Tpl<'a> {
                $($struct_fields)*
                #[allow(dead_code)]
                _phantom: std::marker::PhantomData<&'a ()>,
            }

            Tpl { $($init_fields)* _phantom: std::marker::PhantomData }.to_string().trim().to_string()
        }
    };
}
