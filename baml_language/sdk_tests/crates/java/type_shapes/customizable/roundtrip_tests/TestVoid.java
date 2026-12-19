package roundtrip_tests;


import org.junit.jupiter.api.Test;

class TestVoid {

    @Test
    void test_void_no_op() {
        org.junit.jupiter.api.Assertions.assertDoesNotThrow(() -> baml_sdk.void$.Fns.no_op());
    }
}
