#[cfg(test)]
sdk_test_harness_runner::swift::test_suite! {
    fixture docstrings_etc;
    fixture function_calls;
    fixture llm_functions later
        "sdkgen_swift does not emit the stream_e2e_* streaming projections \
         TestStreamingE2E.swift calls — see _BamlSkipped.swift in the generated tree";
    fixture type_shapes;
    fixture unsupported_only;
}
