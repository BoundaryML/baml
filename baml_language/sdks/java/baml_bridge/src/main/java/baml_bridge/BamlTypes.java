package baml_bridge;

import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

public final class BamlTypes {
    private final LinkedHashMap<String, BamlType> bindings;

    private BamlTypes(LinkedHashMap<String, BamlType> bindings) {
        this.bindings = bindings;
    }

    public static BamlTypes of(String name, BamlType type) {
        LinkedHashMap<String, BamlType> m = new LinkedHashMap<>();
        m.put(requireName(name), requireType(type, name));
        return new BamlTypes(m);
    }

    public BamlTypes and(String name, BamlType type) {
        requireName(name);
        requireType(type, name);
        if (bindings.containsKey(name)) {
            throw new IllegalArgumentException("duplicate type binding name: " + name);
        }
        LinkedHashMap<String, BamlType> next = new LinkedHashMap<>(bindings);
        next.put(name, type);
        return new BamlTypes(next);
    }

    public boolean isEmpty() {
        return bindings.isEmpty();
    }

    public Map<String, BamlType> asMap() {
        return java.util.Collections.unmodifiableMap(bindings);
    }

    public Set<Map.Entry<String, BamlType>> bindings() {
        return Collections.unmodifiableMap(bindings).entrySet();
    }

    private static String requireName(String name) {
        Objects.requireNonNull(name, "binding name");
        if (name.isEmpty()) {
            throw new IllegalArgumentException("binding name must be non-empty");
        }
        return name;
    }

    private static BamlType requireType(BamlType type, String name) {
        if (type == null) {
            throw new IllegalArgumentException("null type for binding '" + name + "'");
        }
        return type;
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof BamlTypes other && bindings.equals(other.bindings);
    }

    @Override
    public int hashCode() {
        return bindings.hashCode();
    }

    @Override
    public String toString() {
        return "BamlTypes" + bindings;
    }
}
