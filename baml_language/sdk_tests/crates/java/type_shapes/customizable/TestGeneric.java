import static org.junit.jupiter.api.Assertions.assertEquals;

import baml_sdk.generics.Fns;
import baml_sdk.generics.WrapperMethods;
import org.junit.jupiter.api.Test;

class TestGeneric {

    @Test
    void test_generic_generic() {
        WrapperMethods<String> w = Fns.make_wrapper_methods("hello");
        assertEquals("hello", w.get_value_or_marker());
    }

    @Test
    void test_generic_generic_wrapper_get_value() {
        WrapperMethods<String> w = Fns.make_wrapper_methods("hello");
        assertEquals("hello", w.get_value());
    }
}
