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

#[tokio::test]
async fn output_format_allows_finite_union_of_generic_specializations_and_rejects_fan_fast() {
    let union_output = baml_test!(
        r##"
        class Z<A> {
            value A
            next Z<int[]> | Z<int[][]> | Z<int[][][]>?
        }

        function main() -> string {
            ai.internal.render_output_format(Z<int>.type())
        }
        "##
    );
    let text = match union_output.result {
        Ok(bex_engine::BexExternalValue::String(s)) => s,
        other => panic!("expected Z<int> finite union chain to render, got {other:?}"),
    };
    for expected in [
        "Z<int[]> {",
        "Z<int[][]> {",
        "Z<int[][][]> {",
        "Z<int[]> or Z<int[][]> or Z<int[][][]> or null",
    ] {
        assert!(
            text.contains(expected),
            "expected {expected:?} in rendered Z schema, got:\n{text}"
        );
    }

    let fan_output = baml_test!(
        r##"
        class Fan<T> {
            a Fan<(T, T)>?
            b Fan<(T, T)>?
            c Fan<(T, T)>?
            d Fan<(T, T)>?
            e Fan<(T, T)>?
            f Fan<(T, T)>?
            g Fan<(T, T)>?
            h Fan<(T, T)>?
            i Fan<(T, T)>?
            j Fan<(T, T)>?
            k Fan<(T, T)>?
            l Fan<(T, T)>?
        }

        function main() -> string {
            let rt = Fan<int>.type();
            let render_ctx = ai.Context {
                client: ai.ContextClient {
                    name: "test",
                    provider: "openai",
                    default_role: "user",
                    allowed_roles: ["user"],
                },
                tags: {},
                _output_format: ai.internal.build_output_format(rt),
            };
            render_ctx.output_format()
        }
        "##
    );
    let Err(bex_engine::EngineError::UnhandledThrow {
        value,
        is_panic: true,
        ..
    }) = fan_output.result
    else {
        panic!(
            "expected Fan<int> to fail with recursive generic expansion panic, got: {:?}",
            fan_output.result
        );
    };
    let detail = format!("{value:?}");
    assert!(
        detail.contains("Non-regular recursive generic class 'Fan' expands from 'Fan<int>'"),
        "expected Fan expansion diagnostic, got {detail:?}"
    );
}

#[tokio::test]
async fn output_format_and_reaches_media_bound_expanding_llm_shapes() {
    let build_only = baml_test!(
        r##"
        class GrowShape<T> {
            raw string

            implements sap.FromLlmOutput {
                type Shape = GrowShape<T[]>

                function from_llm_output(shape: GrowShape<T[]>) -> GrowShape<T> throws baml.json.DecodeError {
                    GrowShape<T> { raw: shape.raw }
                }
            }
        }

        function main() -> string {
            let _ = ai.internal.build_output_format(GrowShape<int>.type());
            "built"
        }
        "##
    );
    assert_eq!(
        build_only
            .result
            .expect("build_output_format should succeed without panicking"),
        bex_engine::BexExternalValue::String("built".into())
    );

    let output = baml_test!(
        r##"
        class GrowShape<T> {
            raw string

            implements sap.FromLlmOutput {
                type Shape = GrowShape<T[]>

                function from_llm_output(shape: GrowShape<T[]>) -> GrowShape<T> throws baml.json.DecodeError {
                    GrowShape<T> { raw: shape.raw }
                }
            }
        }

        function main() -> string {
            let media_res = {
                let _ = ai.internal.reaches_media(GrowShape<int>.type());
                "returned"
            } catch (e) {
                baml.errors.Unsupported => "unsupported",
                _ => "other",
            };
            let rt = GrowShape<int>.type();
            let render_ctx = ai.Context {
                client: ai.ContextClient {
                    name: "test",
                    provider: "openai",
                    default_role: "user",
                    allowed_roles: ["user"],
                },
                tags: {},
                _output_format: ai.internal.build_output_format(rt),
            };
            let _ = render_ctx.output_format();
            media_res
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
            "expected GrowShape<int> to fail with deferred render panic, got: {:?}",
            output.result
        );
    };
    let detail = format!("{value:?}");
    assert!(
        detail.contains("Non-regular recursive generic class 'GrowShape' expands from 'GrowShape<int>' to 'GrowShape<int[]>'"),
        "expected GrowShape expansion diagnostic, got {detail:?}"
    );

    let media_only = baml_test!(
        r##"
        class GrowShape<T> {
            raw string

            implements sap.FromLlmOutput {
                type Shape = GrowShape<T[]>

                function from_llm_output(shape: GrowShape<T[]>) -> GrowShape<T> throws baml.json.DecodeError {
                    GrowShape<T> { raw: shape.raw }
                }
            }
        }

        function main() -> string {
            {
                let _ = ai.internal.reaches_media(GrowShape<int>.type());
                "returned"
            } catch (e) {
                baml.errors.Unsupported => "unsupported",
                _ => "other",
            }
        }
        "##
    );
    assert_eq!(
        media_only.result.expect("reaches_media should terminate"),
        bex_engine::BexExternalValue::String("unsupported".into())
    );
}
