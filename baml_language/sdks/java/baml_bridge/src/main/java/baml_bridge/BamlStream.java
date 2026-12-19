package baml_bridge;

import java.util.concurrent.CompletableFuture;

public final class BamlStream<T> {
    private static final String[] SELF_NAMES = {"self"};

    private final BamlHandle handle;
    private final String classFqn;
    private final BamlType valueType;

    private BamlStream(BamlHandle handle, BamlType valueType) {
        if (handle.classFqn() == null || handle.classFqn().isBlank()) {
            throw new IllegalArgumentException(
                    "tagged stream handle is missing its carried BAML class identity");
        }
        this.handle = handle;
        this.classFqn = handle.classFqn();
        this.valueType = valueType;
    }

    public static BamlStream<?> fromHandle(BamlHandle handle) {
        return new BamlStream<>(handle, null);
    }

    public static BamlStream<?> fromHandle(BamlHandle handle, BamlType valueType) {
        return new BamlStream<>(handle, valueType);
    }

    public BamlType valueType() {
        return valueType;
    }

    public BamlHandle bamlHandle() {
        return handle;
    }

    public String bamlClassFqn() {
        return classFqn;
    }

    String methodFqn(String method) {
        return classFqn + "." + method;
    }

    @SuppressWarnings("unchecked")
    public T next() {
        return (T) BamlFfi.callSync(methodFqn("next"), SELF_NAMES, new Object[] {this}, null);
    }

    @SuppressWarnings("unchecked")
    public CompletableFuture<T> next_async() {
        return (CompletableFuture<T>) (CompletableFuture<?>)
                BamlFfi.callAsync(methodFqn("next"), SELF_NAMES, new Object[] {this}, null);
    }

    @SuppressWarnings("unchecked")
    public T get_final() {
        return (T) BamlFfi.callSync(methodFqn("final"), SELF_NAMES, new Object[] {this}, valueType);
    }

    @SuppressWarnings("unchecked")
    public CompletableFuture<T> get_final_async() {
        return (CompletableFuture<T>) (CompletableFuture<?>)
                BamlFfi.callAsync(methodFqn("final"), SELF_NAMES, new Object[] {this}, valueType);
    }

    public T next(InvocationOptions baml) {
        return (T) BamlFfi.callSync(methodFqn("next"), SELF_NAMES, new Object[] {this}, null, baml);
    }

    public CompletableFuture<T> next_async(InvocationOptions baml) {
        return (CompletableFuture<T>) (CompletableFuture<?>)
                BamlFfi.callAsync(methodFqn("next"), SELF_NAMES, new Object[] {this}, null, baml);
    }

    public T get_final(InvocationOptions baml) {
        return (T) BamlFfi.callSync(methodFqn("final"), SELF_NAMES, new Object[] {this}, valueType, baml);
    }

    public CompletableFuture<T> get_final_async(InvocationOptions baml) {
        return (CompletableFuture<T>) (CompletableFuture<?>)
                BamlFfi.callAsync(methodFqn("final"), SELF_NAMES, new Object[] {this}, valueType, baml);
    }
}
