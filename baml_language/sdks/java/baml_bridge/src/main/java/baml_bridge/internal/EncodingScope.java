package baml_bridge.internal;

import baml_bridge.BamlHandle;
import java.util.ArrayList;
import java.util.List;

public final class EncodingScope implements AutoCloseable {
    private static final ThreadLocal<EncodingScope> CURRENT = new ThreadLocal<>();
    private final EncodingScope prior;
    private final List<Runnable> rollbacks = new ArrayList<>();
    private boolean submitted;

    public EncodingScope() {
        prior = CURRENT.get();
        CURRENT.set(this);
    }

    public static void own(long key, int kind) {
        if (key != 0) {
            onRollback(() -> new BamlHandle(key, kind).close());
        }
    }

    public static void onRollback(Runnable rollback) {
        EncodingScope active = CURRENT.get();
        if (active != null) {
            active.rollbacks.add(rollback);
        }
    }

    public void submitted() {
        submitted = true;
    }

    @Override
    public void close() {
        if (prior == null) {
            CURRENT.remove();
        } else {
            CURRENT.set(prior);
        }
        if (!submitted) {
            for (Runnable rollback : rollbacks) {
                rollback.run();
            }
        }
        rollbacks.clear();
    }
}
