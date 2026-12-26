//! BEP-066 R-3 executable oracles now live in
//! `baml_src/runtime_render_identity/` as native BAML tests. This file
//! keeps only the host-boundary case: `ai.OutputFormat._render` declares
//! `throws never` yet panics for a program the compiler admitted but cannot
//! render, so the panic is uncatchable by ordinary `catch` in BAML and still
//! carries the render diagnostic.

use baml_tests::baml_test;

#[tokio::test]
async fn output_format_surfaces_deferred_recursive_generic_error() {
    let output = baml_test!(
        r##"
        class Chain<T> {
            next Chain<Chain<T>>
        }

        function main() -> string {
            let rt = Chain<int>.type()
            let render_ctx = ai.Context {
                client: ai.ContextClient {
                    name: "test",
                    provider: "openai",
                    default_role: "user",
                    allowed_roles: ["user"],
                },
                tags: {},
                _output_format: ai.internal.build_output_format(rt),
            }
            render_ctx.output_format()
        }
        "##
    );

    let Err(bex_engine::EngineError::UnhandledThrow {
        value,
        is_panic: true,
        ..
    }) = output.result
    else {
        panic!(
            "expected a render panic carrying the diagnostic, got: {:?}",
            output.result
        );
    };
    let detail = format!("{value:?}");
    assert!(
        detail.contains("UserPanic"),
        "expected UserPanic, got {detail:?}"
    );
    assert!(
        detail.contains(
            "Non-regular recursive generic class 'Chain' expands from 'Chain<int>' to 'Chain<Chain<int>>'"
        ),
        "the render diagnostic survives, got {detail:?}"
    );
}

#[tokio::test]
async fn output_format_allows_finite_shifted_generic_chain() {
    let output = baml_test!(
        r##"
        class Shift<A, B> {
            a A
            b B
            next Shift<B, int[][]>?
        }

        function main() -> string {
            let rt = Shift<int, int[]>.type()
            let render_ctx = ai.Context {
                client: ai.ContextClient {
                    name: "test",
                    provider: "openai",
                    default_role: "user",
                    allowed_roles: ["user"],
                },
                tags: {},
                _output_format: ai.internal.build_output_format(rt),
            }
            render_ctx.output_format()
        }
        "##
    );

    let text = match output.result {
        Ok(bex_engine::BexExternalValue::String(s)) => s,
        other => panic!("expected Shift<int, int[]> to render, got {other:?}"),
    };
    assert!(
        text.contains("Shift"),
        "expected Shift schema in output, got:\n{text}"
    );
}

#[tokio::test]
async fn skipped_growing_generic_and_nested_wrap_terminate() {
    let output = baml_test!(
        r##"
        class Grow<T> {
            next Grow<T[]>
        }

        class Holder {
            hidden Grow<int> @sap.Skip()
            label string
        }

        class Wrap<T> {
            x T
        }

        class WrapHolder {
            wrapped Wrap<Wrap<int>> @sap.Skip()
            label string
        }

        function main() -> string {
            let fmt_holder = ai.internal.render_output_format(Holder.type());
            let media_holder = ai.internal.reaches_media(Holder.type());
            let fmt_wrap = ai.internal.render_output_format(WrapHolder.type());
            let media_wrap = ai.internal.reaches_media(WrapHolder.type());
            `${fmt_holder.length() > 0}|${media_holder}|${fmt_wrap.length() > 0}|${media_wrap}`
        }
        "##
    );

    assert_eq!(
        output.result.expect("program should succeed"),
        bex_engine::BexExternalValue::String("true|false|true|false".into())
    );
}
