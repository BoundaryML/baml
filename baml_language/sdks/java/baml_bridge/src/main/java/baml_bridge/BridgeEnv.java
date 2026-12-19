package baml_bridge;

public final class BridgeEnv {
    private BridgeEnv() {}

    public static void set(String name, String value) {
        BamlFfi.nativeEnvSet(name, value);
    }

    public static void unset(String name) {
        BamlFfi.nativeEnvUnset(name);
    }
}
