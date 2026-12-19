package baml_bridge;

import java.util.Objects;

public final class BamlTypedCallable {
    private final Object callable;
    private final BamlType functionType;

    public BamlTypedCallable(Object callable, BamlType functionType) {
        this.callable = Objects.requireNonNull(callable, "callable");
        this.functionType = Objects.requireNonNull(functionType, "functionType");
        if (functionType.kind() != BamlType.Kind.FUNCTION) {
            throw new IllegalArgumentException(
                    "a callable's type must be a function type, not " + functionType);
        }
    }

    public static BamlTypedCallable orNull(Object callable, BamlType functionType) {
        return callable == null ? null : new BamlTypedCallable(callable, functionType);
    }

    public Object callable() {
        return callable;
    }

    public BamlType functionType() {
        return functionType;
    }

    public BamlType[] positionalDescs() {
        return functionType.functionParams().stream()
                .filter(param -> !param.optional())
                .map(BamlType.Param::type)
                .toArray(BamlType[]::new);
    }

    public String[] optionalNames() {
        return functionType.functionParams().stream()
                .filter(BamlType.Param::optional)
                .map(BamlType.Param::name)
                .toArray(String[]::new);
    }

    public BamlType[] optionalDescs() {
        return functionType.functionParams().stream()
                .filter(BamlType.Param::optional)
                .map(BamlType.Param::type)
                .toArray(BamlType[]::new);
    }

    public BamlType returnDesc() {
        return functionType.functionReturn();
    }
}
