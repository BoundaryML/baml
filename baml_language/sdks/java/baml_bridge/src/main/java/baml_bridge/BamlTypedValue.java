package baml_bridge;

import java.util.Objects;

public record BamlTypedValue(Object value, BamlType type) {
    public BamlTypedValue {
        Objects.requireNonNull(type, "type");
    }
}
