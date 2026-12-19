pub mod engine;
pub mod stdlib_prefix;

#[macro_export]
macro_rules! baml_test {
    ($source:expr) => {
        $crate::engine::run_test(
            $source,
            "main",
            $crate::engine::IndexMap::new(),
            $crate::engine::OptLevel::One,
        )
        .await
    };
    (baml: $source:expr $(,)?) => {
        $crate::engine::run_test(
            $source,
            "main",
            $crate::engine::IndexMap::new(),
            $crate::engine::OptLevel::One,
        )
        .await
    };
    (baml: $source:expr, entry: $entry:expr $(,)?) => {
        $crate::engine::run_test(
            $source,
            $entry,
            $crate::engine::IndexMap::new(),
            $crate::engine::OptLevel::One,
        )
        .await
    };
    (baml: $source:expr, args: { $($k:literal => $v:expr),* $(,)? } $(,)?) => {{
        let mut __args = $crate::engine::IndexMap::new();
        $( __args.insert($k, $v); )*
        $crate::engine::run_test(
            $source,
            "main",
            __args,
            $crate::engine::OptLevel::One,
        )
        .await
    }};
    (baml: $source:expr, entry: $entry:expr, args: { $($k:literal => $v:expr),* $(,)? } $(,)?) => {{
        let mut __args = $crate::engine::IndexMap::new();
        $( __args.insert($k, $v); )*
        $crate::engine::run_test(
            $source,
            $entry,
            __args,
            $crate::engine::OptLevel::One,
        )
        .await
    }};
    (baml: $source:expr, opt: $opt:expr $(,)?) => {
        $crate::engine::run_test(
            $source,
            "main",
            $crate::engine::IndexMap::new(),
            $opt,
        )
        .await
    };
    (baml: $source:expr, entry: $entry:expr, opt: $opt:expr $(,)?) => {
        $crate::engine::run_test(
            $source,
            $entry,
            $crate::engine::IndexMap::new(),
            $opt,
        )
        .await
    };
    (baml: $source:expr, args: { $($k:literal => $v:expr),* $(,)? }, opt: $opt:expr $(,)?) => {{
        let mut __args = $crate::engine::IndexMap::new();
        $( __args.insert($k, $v); )*
        $crate::engine::run_test(
            $source,
            "main",
            __args,
            $opt,
        )
        .await
    }};
    (baml: $source:expr, entry: $entry:expr, args: { $($k:literal => $v:expr),* $(,)? }, opt: $opt:expr $(,)?) => {{
        let mut __args = $crate::engine::IndexMap::new();
        $( __args.insert($k, $v); )*
        $crate::engine::run_test(
            $source,
            $entry,
            __args,
            $opt,
        )
        .await
    }};
    (baml: $source:expr, show_auto_derive: $sad:expr $(,)?) => {
        $crate::engine::run_test_with_options(
            $source,
            "main",
            $crate::engine::IndexMap::new(),
            $crate::engine::OptLevel::One,
            $sad,
        )
        .await
    };
    (baml: $source:expr, entry: $entry:expr, show_auto_derive: $sad:expr $(,)?) => {
        $crate::engine::run_test_with_options(
            $source,
            $entry,
            $crate::engine::IndexMap::new(),
            $crate::engine::OptLevel::One,
            $sad,
        )
        .await
    };
}

#[cfg(test)]
macro_rules! assert_compiler2_snapshot {
    ($snapshot_path:expr, $name:expr, $output:expr) => {
        insta::with_settings!({ snapshot_path => $snapshot_path, omit_expression => true }, {
            insta::assert_snapshot!($name, $output);
        });
    };
}

#[cfg(test)]
pub mod compiler2_hir;

#[cfg(test)]
pub mod compiler2_hir_ty;
pub mod effects;

#[cfg(test)]
pub mod compiler2_tir;

#[cfg(test)]
pub mod compiler2_mir;

#[cfg(test)]
pub mod compiler2_emit;

#[cfg(test)]
pub mod corpus;

#[cfg(test)]
pub mod ast_dump;

#[cfg(test)]
pub mod incremental;

#[cfg(test)]
pub mod type_spec;

#[cfg(test)]
pub mod string_literals;

#[cfg(test)]
pub mod utils;

#[cfg(test)]
include!("generated_tests.rs");
