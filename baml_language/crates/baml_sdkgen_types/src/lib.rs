mod descriptor;
pub use baml_type::json_tags;
mod embedded_bytecode;
mod errors;
mod generator_fields;
mod naming;
mod output_writer;
mod routing;
mod skip_warning;
mod string_literal;
mod symbols;
mod ty;
mod type_queries;
pub use baml_base::dependency_root_segments;
pub use baml_type::ClassCrossing;
pub use descriptor::*;
pub use embedded_bytecode::embedded_bytecode_base64;
pub use errors::*;
pub use generator_fields::*;
pub use naming::{Candidate, Case, allocate_distinct, allocate_one};
pub use output_writer::*;
pub use routing::namespace_segments;
pub use skip_warning::SkipWarning;
pub use string_literal::quoted_string;
pub use symbols::*;
pub use ty::*;
pub use type_queries::{is_nullable, public_interface_tokens};

#[macro_export]
macro_rules! render_fn {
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
