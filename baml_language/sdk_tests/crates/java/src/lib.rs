#[cfg(test)]
sdk_test_harness_runner::java::test_suite! {
    fixture docstrings_etc   { junit: on    }
    fixture function_calls   { junit: on    }
    fixture llm_functions    { junit: on    }
    fixture type_shapes      { junit: on    }
    fixture unsupported_only { junit: later }
}
