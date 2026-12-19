package baml_bridge;

public abstract class BamlOpaque {
    private final BamlHandle handle;

    protected BamlOpaque(BamlHandle handle) {
        if (handle.handleType() != BamlHandle.ADT_RUNTIME_VALUE) {
            throw new IllegalArgumentException(
                    "an opaque instance is an ADT_RUNTIME_VALUE handle, received handle type "
                            + handle.handleType());
        }
        this.handle = handle;
    }

    public final BamlHandle bamlHandle() {
        return handle;
    }

    @Override
    public final boolean equals(Object o) {
        return o instanceof BamlOpaque other
                && other.getClass() == getClass()
                && other.handle.key() == handle.key();
    }

    @Override
    public final int hashCode() {
        return Long.hashCode(handle.key());
    }
}
