import static org.junit.jupiter.api.Assertions.assertEquals;

import baml_sdk.Fns;
import org.junit.jupiter.api.Test;

class TestMain {

    @Test
    void test_main_hello_world_returns_literal() {
        assertEquals("hello world", Fns.hello_world());
    }

    @Test
    void test_main_single_required_arg_round_trips() {
        assertEquals("hi", Fns.single_required_arg("hi"));
    }
}
