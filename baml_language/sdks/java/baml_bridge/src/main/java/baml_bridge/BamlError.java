package baml_bridge;

import java.util.List;

public class BamlError extends RuntimeException {
    private static final long serialVersionUID = 1L;

    private final transient Object value;
    private final List<String> bamlTrace;
    private final String className;

    public BamlError(Object value, List<String> bamlTrace, String className) {
        super(formatMessage(className, value));
        this.value = value;
        this.bamlTrace = bamlTrace == null ? List.of() : List.copyOf(bamlTrace);
        this.className = className;
    }

    public BamlError(Object value) {
        this(value, List.of(), null);
    }

    public Object value() {
        return value;
    }

    public List<String> baml_trace() {
        return bamlTrace;
    }

    public String class_name() {
        return className;
    }

    static String formatMessage(String className, Object value) {
        String name = className != null ? className : (value == null ? "BamlError" : value.getClass().getName());
        return name + ": " + value;
    }
}
