import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlHandle;
import baml_bridge.BamlType;
import baml_bridge.BamlTypes;
import java.util.List;
import org.junit.jupiter.api.Test;

class TestRuntimeTypes {

    private static final String DOC = "{\"title\": \"t\", \"body\": null, \"word_count\": 2}";

    @Test
    void test_a_runtime_declarations_type_value_holds_it_and_states_it_again() {
        Object returned = baml_sdk.lorem.Fns.hs7_collision_type();
        BamlType collision = assertInstanceOf(BamlType.class, returned);
        assertEquals(BamlType.Kind.CLASS, collision.kind());
        assertNull(collision.fqn());
        assertTrue(collision.isStatable());

        Object value = baml_sdk.baml.json.Fns.decode(DOC, BamlTypes.of("T", collision));
        BamlHandle instance = assertInstanceOf(BamlHandle.class, value);
        assertEquals(BamlHandle.ADT_RUNTIME_VALUE, instance.handleType());

        BamlType either = BamlType.union(collision, BamlType.list(collision));
        for (int i = 0; i < 3; i++) {
            Object many = baml_sdk.baml.json.Fns.decode("[" + DOC + ", " + DOC + "]", BamlTypes.of("T", either));
            List<?> items = assertInstanceOf(List.class, many);
            assertEquals(2, items.size());
            Object one = baml_sdk.baml.json.Fns.decode(DOC, BamlTypes.of("T", either));
            assertInstanceOf(BamlHandle.class, one);
        }
    }
}
