package baml_bridge;

import java.util.List;
import java.util.concurrent.CancellationException;

public class BamlCancelledError extends CancellationException {
    private static final long serialVersionUID = 1L;

    private final transient Object value;
    private final List<String> bamlTrace;
    private final String className;

    public BamlCancelledError(Object value, List<String> bamlTrace, String className) {
        super(BamlError.formatMessage(className, value));
        this.value = value;
        this.bamlTrace = bamlTrace == null ? List.of() : List.copyOf(bamlTrace);
        this.className = className;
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
}
