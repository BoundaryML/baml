package baml_bridge;

import java.util.List;
import java.util.Map;

public interface BamlHostCallable {

    Object __bamlDispatch(List<Object> positional, Map<String, Object> optional);
}
