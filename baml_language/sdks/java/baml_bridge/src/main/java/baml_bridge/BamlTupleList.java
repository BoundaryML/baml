package baml_bridge;

import java.util.AbstractList;
import java.util.List;
import java.util.RandomAccess;

public final class BamlTupleList extends AbstractList<Object> implements RandomAccess {
    private final BamlType tupleType;
    private final Object[] elements;
    private final Object[] slotValues;

    private BamlTupleList(BamlType tupleType, List<Object> elements, List<Object> slotValues) {
        this.tupleType = tupleType;
        this.elements = elements.toArray();
        this.slotValues = slotValues.toArray();
    }

    public static BamlTupleList of(BamlType tupleType, List<Object> elements, List<Object> slotValues) {
        if (tupleType.kind() != BamlType.Kind.TUPLE
                || elements.size() != tupleType.tupleItems().size()
                || slotValues.size() != elements.size()) {
            throw new IllegalArgumentException(
                    "a " + tupleType + " list needs exactly one entry per slot, not " + elements.size());
        }
        return new BamlTupleList(tupleType, elements, slotValues);
    }

    public BamlType tupleType() {
        return tupleType;
    }

    Object[] slotValues() {
        return slotValues.clone();
    }

    @Override
    public Object get(int index) {
        return elements[index];
    }

    @Override
    public int size() {
        return elements.length;
    }
}
