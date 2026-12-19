import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlHandle;
import baml_bridge.BamlType;
import baml_bridge.BamlTypedCallable;
import baml_bridge.HostCalls;
import baml_sdk.host_value_tests.Fns;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

class TestHostValues {
    private static BamlHandle hostValue(Supplier<Long> value) {
        long key = HostCalls.registerCallable(
                new BamlTypedCallable(value, BamlType.function(List.of(), BamlType.INT, BamlType.UNKNOWN)));
        return new BamlHandle(key, BamlHandle.HOST_VALUE_OPAQUE);
    }

    private static void giveBack(BamlHandle sent, Supplier<Long> value) throws InterruptedException {
        HostCalls.release(sent.key(), 1);
        TestHostCallables.awaitReleased(value);
    }

    @Test
    @Timeout(value = 60, unit = TimeUnit.SECONDS)
    void test_host_value_back_decodes_after_baml_collects_garbage() throws InterruptedException {
        baml_sdk.baml.sys.Fns.collect_garbage();
        for (int i = 0; i < 16; i++) {
            long round = i;
            Supplier<Long> value = () -> round;
            BamlHandle sent = hostValue(value);
            BamlHandle back = Fns.echo_host_value(sent);
            assertEquals(sent.key(), back.key());
            HostCalls.release(sent.key(), 1);
            baml_sdk.baml.sys.Fns.collect_garbage();
            assertTrue(HostCalls.holds(value), "the pin keeps the key");
            assertTrue(Fns.same_host_value(back, back));
            assertSame(value, ((BamlTypedCallable) HostCalls.lookup(back.key())).callable());
            back.close();
            TestHostCallables.awaitReleased(value);
        }
    }

    @Test
    @Timeout(value = 60, unit = TimeUnit.SECONDS)
    void test_host_value_decoded_twice_is_one_value() throws InterruptedException {
        Supplier<Long> value = () -> 2L;
        BamlHandle sent = hostValue(value);
        List<BamlHandle> back = Fns.twice_host_value(sent);
        assertEquals(2, back.size());
        assertEquals(back.get(0).key(), back.get(1).key());
        assertSame(HostCalls.lookup(back.get(0).key()), HostCalls.lookup(back.get(1).key()));
        assertTrue(Fns.same_host_value(back.get(0), back.get(1)));
        back.forEach(BamlHandle::close);
        giveBack(sent, value);
    }
}
