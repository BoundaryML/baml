package baml_bridge;

import baml_bridge.internal.ProtoReader;

import java.lang.ref.Reference;
import java.lang.ref.ReferenceQueue;
import java.lang.ref.WeakReference;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.util.Collection;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.Function;

public final class TypeRegistry {
    private static final ConcurrentHashMap<String, ClassEntry> classesByFqn = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, EnumEntry> enumsByFqn = new ConcurrentHashMap<>();

    private static final ConcurrentHashMap<String, ClassEntry> classesByJavaName = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, EnumEntry> enumsByJavaName = new ConcurrentHashMap<>();

    private static final ConcurrentHashMap<String, OpaqueEntry> opaquesByFqn = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, String> opaqueFqnsByJavaName = new ConcurrentHashMap<>();

    private static final ConcurrentHashMap<List<BamlType>, UnionEntry> unionsByArms = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, UnionEntry> unionsByFqn = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, UnionRecordEntry> unionRecordsByJavaName =
            new ConcurrentHashMap<>();
    private static final Map<String, String> unionAliasFqnByRecordName = new ConcurrentHashMap<>();

    private static final ConcurrentHashMap<String, BamlType> aliasBodiesByFqn = new ConcurrentHashMap<>();

    private static final ConcurrentHashMap<BamlType, TupleEntry> tuplesByType = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, TupleEntry> tuplesByJavaName = new ConcurrentHashMap<>();

    static {
        registerClass(
                baml_sdk.ai.stream.Done.FQN,
                "baml_sdk.ai.stream.Done",
                new String[0]);
    }

    private TypeRegistry() {}

    public static void registerClass(String bamlFqn, String javaClassName, String[] fieldOrder) {
        registerClass(bamlFqn, javaClassName, fieldOrder, null);
    }

    public static void registerClass(
            String bamlFqn, String javaClassName, String[] fieldOrder, BamlType[] fieldDescs) {
        registerClass(bamlFqn, javaClassName, fieldOrder, fieldDescs, null);
    }

    public static void registerClass(
            String bamlFqn,
            String javaClassName,
            String[] fieldOrder,
            BamlType[] fieldDescs,
            String[] typeParams) {
        if (fieldDescs != null && fieldDescs.length != fieldOrder.length) {
            throw new IllegalArgumentException(
                    "class field descriptor length mismatch for " + bamlFqn + ": "
                            + fieldOrder.length + " fields vs " + fieldDescs.length + " descriptors");
        }
        ClassEntry entry = new ClassEntry(bamlFqn, javaClassName, fieldOrder, fieldDescs, typeParams);
        if (classesByFqn.putIfAbsent(bamlFqn, entry) == null) {
            classesByJavaName.putIfAbsent(javaClassName, entry);
        }
    }

    public static void registerEnum(
            String bamlFqn, String javaClassName, String[] javaConstants, String[] wireNames) {
        if (javaConstants.length != wireNames.length) {
            throw new IllegalArgumentException(
                    "enum arrays length mismatch for " + bamlFqn + ": "
                            + javaConstants.length + " constants vs " + wireNames.length + " wire names");
        }
        EnumEntry entry = new EnumEntry(bamlFqn, javaClassName, javaConstants, wireNames);
        if (enumsByFqn.putIfAbsent(bamlFqn, entry) == null) {
            enumsByJavaName.putIfAbsent(javaClassName, entry);
        }
    }

    public static void registerOpaqueClass(String bamlFqn, String javaClassName) {
        if (opaquesByFqn.putIfAbsent(bamlFqn, new OpaqueEntry(javaClassName)) == null) {
            opaqueFqnsByJavaName.putIfAbsent(javaClassName, bamlFqn);
        }
    }

    public static void bindOpaqueFactory(
            String bamlFqn, Function<BamlHandle, ? extends BamlOpaque> factory) {
        OpaqueEntry entry = opaquesByFqn.get(bamlFqn);
        if (entry == null) {
            throw new IllegalStateException(bamlFqn + " is not a registered opaque class");
        }
        entry.factory.compareAndSet(null, factory);
    }

    public static void registerUnion(
            String sealedInterfaceName, BamlType[] armTokens, String[] recordNames) {
        UnionEntry entry = newUnionEntry(sealedInterfaceName, armTokens, recordNames);
        putUnion(unionsByArms, armKey(List.of(armTokens)), entry);
    }

    private static List<BamlType> armKey(Collection<BamlType> arms) {
        return List.copyOf(new TreeSet<>(arms));
    }

    public static void registerUnionAlias(
            String aliasFqn, String sealedInterfaceName, BamlType[] armTokens, String[] recordNames) {
        UnionEntry entry = newUnionEntry(sealedInterfaceName, armTokens, recordNames);
        putUnion(unionsByFqn, aliasFqn, entry);
        for (String recordName : recordNames) {
            unionAliasFqnByRecordName.putIfAbsent(recordName, aliasFqn);
        }
    }

    public static void registerAliasBody(String aliasFqn, BamlType body) {
        BamlType existing = aliasBodiesByFqn.putIfAbsent(aliasFqn, body);
        if (existing != null && !existing.equals(body)) {
            throw new IllegalStateException(
                    "conflicting alias registration for '" + aliasFqn + "': already "
                            + existing + ", refused " + body);
        }
    }

    public static BamlType aliasBody(BamlType alias) {
        if (alias.kind() != BamlType.Kind.TYPE_ALIAS) {
            throw new IllegalArgumentException("not a type alias: " + alias);
        }
        BamlType body = aliasBodiesByFqn.get(alias.fqn());
        if (body == null) {
            throw new IllegalStateException(
                    "the type alias `" + alias.fqn() + "` has no registered body; "
                            + "regenerate the SDK");
        }
        return body;
    }

    public static String unionAliasFqn(Object record) {
        return unionAliasFqnByRecordName.get(record.getClass().getName());
    }

    private static UnionEntry newUnionEntry(
            String sealedInterfaceName, BamlType[] armTokens, String[] recordNames) {
        if (armTokens.length != recordNames.length) {
            throw new IllegalArgumentException(
                    "union arrays length mismatch for " + sealedInterfaceName + ": "
                            + armTokens.length + " arm tokens vs " + recordNames.length + " records");
        }
        for (int i = 0; i < recordNames.length; i++) {
            String recordName = recordNames[i];
            unionRecordsByJavaName.putIfAbsent(recordName, new UnionRecordEntry(recordName, i));
        }
        return new UnionEntry(sealedInterfaceName, armTokens, recordNames);
    }

    private static <K> void putUnion(ConcurrentHashMap<K, UnionEntry> map, K key, UnionEntry entry) {
        UnionEntry existing = map.putIfAbsent(key, entry);
        if (existing != null && !existing.sealedInterfaceName.equals(entry.sealedInterfaceName)) {
            throw new IllegalStateException(
                    "conflicting union registration for key '" + key
                            + "': already bound to " + existing.sealedInterfaceName
                            + ", refused rebind to " + entry.sealedInterfaceName);
        }
    }

    public static void registerTuple(String javaRecordName, BamlType tupleType) {
        if (tupleType.kind() != BamlType.Kind.TUPLE) {
            throw new IllegalArgumentException("not a tuple type: " + tupleType);
        }
        TupleEntry entry = new TupleEntry(javaRecordName, tupleType);
        TupleEntry byName = tuplesByJavaName.putIfAbsent(javaRecordName, entry);
        if (byName != null && !byName.tupleType.equals(tupleType)) {
            throw new IllegalStateException(
                    "conflicting tuple registration for " + javaRecordName + ": already "
                            + byName.tupleType + ", refused " + tupleType);
        }
        TupleEntry claimed = byName != null ? byName : entry;
        TupleEntry existing = tuplesByType.putIfAbsent(tupleType, claimed);
        if (existing != null && !existing.javaRecordName.equals(javaRecordName)) {
            tuplesByJavaName.remove(javaRecordName, entry);
            throw new IllegalStateException(
                    "conflicting tuple registration for " + tupleType + ": already bound to "
                            + existing.javaRecordName + ", refused rebind to " + javaRecordName);
        }
    }

    public static Object constructClass(String bamlFqn, Map<String, Object> fields) {
        ClassEntry entry = classesByFqn.get(bamlFqn);
        return entry == null ? null : entry.instantiate(fields);
    }

    public static boolean isOpaqueClass(String bamlFqn) {
        return opaquesByFqn.containsKey(bamlFqn);
    }

    public static BamlOpaque constructOpaque(String bamlFqn, BamlHandle handle) {
        OpaqueEntry entry = opaquesByFqn.get(bamlFqn);
        if (entry == null) {
            throw new IllegalStateException(bamlFqn + " is not a registered opaque class");
        }
        return entry.construct(bamlFqn, handle);
    }

    public static boolean isClass(String bamlFqn) {
        return classesByFqn.containsKey(bamlFqn);
    }

    public static boolean isUnionKey(String fqn) {
        return unionsByFqn.containsKey(fqn);
    }

    public static String[] classFieldOrder(String bamlFqn) {
        ClassEntry entry = classesByFqn.get(bamlFqn);
        return entry == null ? null : entry.fieldOrder;
    }

    public static String[] classTypeParams(String bamlFqn) {
        ClassEntry entry = classesByFqn.get(bamlFqn);
        return entry == null ? null : entry.typeParams;
    }

    public static BamlType[] classFieldDescs(String bamlFqn) {
        ClassEntry entry = classesByFqn.get(bamlFqn);
        return entry == null ? null : entry.fieldDescs;
    }

    public static Object resolveEnum(String bamlFqn, String wireName) {
        EnumEntry entry = enumsByFqn.get(bamlFqn);
        return entry == null ? null : entry.constantFor(wireName);
    }

    public static Object constructTuple(BamlType tupleType, List<Object> items) {
        TupleEntry entry = tuplesByType.get(tupleType);
        return entry == null ? null : entry.instantiate(items);
    }

    public static Object constructUnionForArms(List<BamlType> arms, byte[] valueBytes, Object inner) {
        UnionEntry entry = unionsByArms.get(armKey(arms));
        return entry == null ? null : entry.instantiate(valueBytes, inner);
    }

    public static Object constructUnionForArmsSelected(
            List<BamlType> arms, BamlType selectedType, Object inner) {
        UnionEntry entry = unionsByArms.get(armKey(arms));
        return entry == null ? null : entry.instantiateSelected(selectedType, inner);
    }

    public static Object constructUnionForFqn(String fqn, byte[] valueBytes, Object inner) {
        UnionEntry entry = unionsByFqn.get(fqn);
        return entry == null ? null : entry.instantiate(valueBytes, inner);
    }

    public static Object constructUnionForFqnSelected(
            String fqn, BamlType selectedType, Object inner) {
        UnionEntry entry = unionsByFqn.get(fqn);
        return entry == null ? null : entry.instantiateSelected(selectedType, inner);
    }

    public static Object constructUnionForFqnAtIndex(String fqn, int index, Object inner) {
        UnionEntry entry = unionsByFqn.get(fqn);
        return entry == null ? null : entry.instantiateAt(index, inner);
    }

    public static BamlType unionArmTokenForFqn(String fqn, byte[] valueBytes) {
        UnionEntry entry = unionsByFqn.get(fqn);
        if (entry == null) {
            return null;
        }
        int idx = entry.pickArm(valueBytes);
        return idx < 0 ? null : entry.armTokens[idx];
    }

    public static boolean isUnionRecord(Object obj) {
        return unionRecordsByJavaName.containsKey(obj.getClass().getName());
    }

    public static Object unionRecordInner(Object obj) {
        UnionRecordEntry entry = unionRecordsByJavaName.get(obj.getClass().getName());
        if (entry == null) {
            throw new IllegalStateException("not a registered union record: " + obj.getClass().getName());
        }
        return entry.inner(obj);
    }

    public static int unionRecordArmIndex(Object obj) {
        UnionRecordEntry entry = unionRecordsByJavaName.get(obj.getClass().getName());
        return entry == null ? -1 : entry.armIndex;
    }

    public static TupleWire tupleWire(Object obj) {
        if (obj instanceof BamlTupleList received) {
            return received.tupleType().isStatable()
                    ? new TupleWire(received.tupleType(), received.slotValues())
                    : null;
        }
        TupleEntry entry = tuplesByJavaName.get(obj.getClass().getName());
        return entry == null ? null : entry.encode(obj);
    }

    public static BamlType tupleTypeForJavaClass(Class<?> javaClass) {
        TupleEntry entry = tuplesByJavaName.get(javaClass.getName());
        return entry == null ? null : entry.tupleType;
    }

    public static ClassWire classWire(Object obj) {
        ClassEntry entry = classesByJavaName.get(obj.getClass().getName());
        return entry == null ? null : entry.encode(obj);
    }

    public static EnumWire enumWire(Enum<?> constant) {
        EnumEntry entry = enumsByJavaName.get(constant.getDeclaringClass().getName());
        if (entry == null) {
            return null;
        }
        String wire = entry.wireFor(constant.name());
        return wire == null ? null : new EnumWire(entry.bamlFqn, wire);
    }

    public static String classFqnForJavaClass(Class<?> javaClass) {
        ClassEntry entry = classesByJavaName.get(javaClass.getName());
        return entry == null ? opaqueFqnsByJavaName.get(javaClass.getName()) : entry.bamlFqn;
    }

    public static String enumFqnForJavaClass(Class<?> javaClass) {
        EnumEntry entry = enumsByJavaName.get(javaClass.getName());
        return entry == null ? null : entry.bamlFqn;
    }

    private static final ReferenceQueue<Object> TYPE_ARGS_QUEUE = new ReferenceQueue<>();
    private static final Map<WeakIdentityKey, List<BamlType>> TYPE_ARGS = new HashMap<>();

    public static void bindTypeArgs(Object instance, List<BamlType> typeArgs) {
        if (instance == null || typeArgs == null || typeArgs.isEmpty()) {
            return;
        }
        List<BamlType> snapshot = List.copyOf(typeArgs);
        synchronized (TYPE_ARGS) {
            expungeStaleTypeArgs();
            TYPE_ARGS.put(new WeakIdentityKey(instance, TYPE_ARGS_QUEUE), snapshot);
        }
    }

    public static List<BamlType> typeArgsOf(Object instance) {
        if (instance == null) {
            return List.of();
        }
        synchronized (TYPE_ARGS) {
            expungeStaleTypeArgs();
            List<BamlType> args = TYPE_ARGS.get(new WeakIdentityKey(instance, null));
            return args == null ? List.of() : args;
        }
    }

    private static void expungeStaleTypeArgs() {
        Reference<?> ref;
        while ((ref = TYPE_ARGS_QUEUE.poll()) != null) {
            TYPE_ARGS.remove(ref);
        }
    }

    private static final class WeakIdentityKey extends WeakReference<Object> {
        private final int hash;

        WeakIdentityKey(Object referent, ReferenceQueue<Object> queue) {
            super(referent, queue);
            this.hash = System.identityHashCode(referent);
        }

        @Override
        public int hashCode() {
            return hash;
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) {
                return true;
            }
            if (!(o instanceof WeakIdentityKey other)) {
                return false;
            }
            Object mine = get();
            return mine != null && mine == other.get();
        }
    }

    public static final class ClassWire {
        public final String fqn;
        public final String[] fieldNames;
        public final Object[] fieldValues;
        public final BamlType[] fieldDescs;
        public final String[] typeParams;

        ClassWire(
                String fqn,
                String[] fieldNames,
                Object[] fieldValues,
                BamlType[] fieldDescs,
                String[] typeParams) {
            this.fqn = fqn;
            this.fieldNames = fieldNames;
            this.fieldValues = fieldValues;
            this.fieldDescs = fieldDescs;
            this.typeParams = typeParams;
        }
    }

    public static final class TupleWire {
        public final BamlType type;
        public final Object[] items;

        TupleWire(BamlType type, Object[] items) {
            this.type = type;
            this.items = items;
        }
    }

    public static final class EnumWire {
        public final String fqn;
        public final String wireName;

        EnumWire(String fqn, String wireName) {
            this.fqn = fqn;
            this.wireName = wireName;
        }
    }

    private static final class OpaqueEntry {
        final String javaClassName;
        final AtomicReference<Function<BamlHandle, ? extends BamlOpaque>> factory =
                new AtomicReference<>();

        OpaqueEntry(String javaClassName) {
            this.javaClassName = javaClassName;
        }

        BamlOpaque construct(String bamlFqn, BamlHandle handle) {
            if (factory.get() == null) {
                try {
                    Class.forName(javaClassName);
                } catch (ClassNotFoundException e) {
                    throw new IllegalStateException(
                            "generated class not found on the classpath: " + javaClassName, e);
                }
            }
            Function<BamlHandle, ? extends BamlOpaque> bound = factory.get();
            if (bound == null) {
                throw new IllegalStateException(
                        javaClassName + " did not bind its factory for " + bamlFqn);
            }
            return bound.apply(handle);
        }
    }

    private static final class ClassEntry {
        final String bamlFqn;
        final String javaClassName;
        final String[] fieldOrder;
        final BamlType[] fieldDescs;
        final String[] typeParams;

        private volatile Class<?> resolved;
        private volatile Constructor<?> ctor;
        private volatile Method[] accessors;

        ClassEntry(
                String bamlFqn,
                String javaClassName,
                String[] fieldOrder,
                BamlType[] fieldDescs,
                String[] typeParams) {
            this.bamlFqn = bamlFqn;
            this.javaClassName = javaClassName;
            this.fieldOrder = fieldOrder;
            this.fieldDescs = fieldDescs;
            this.typeParams = typeParams;
        }

        private Class<?> javaClass() {
            Class<?> c = resolved;
            if (c == null) {
                try {
                    c = Class.forName(javaClassName);
                } catch (ClassNotFoundException e) {
                    throw new IllegalStateException(
                            "generated class not found on the classpath: " + javaClassName, e);
                }
                resolved = c;
            }
            return c;
        }

        Object instantiate(Map<String, Object> fields) {
            Constructor<?> c = constructor();
            Object[] args = new Object[fieldOrder.length];
            for (int i = 0; i < fieldOrder.length; i++) {
                args[i] = fields.get(fieldOrder[i]);
            }
            try {
                return c.newInstance(args);
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(
                        "failed to construct " + javaClassName + " from wire fields", e);
            }
        }

        private Constructor<?> constructor() {
            Constructor<?> c = ctor;
            if (c == null) {
                Constructor<?>[] all = javaClass().getConstructors();
                if (all.length == 1) {
                    c = all[0];
                } else {
                    for (Constructor<?> cand : all) {
                        if (cand.getParameterCount() == fieldOrder.length) {
                            c = cand;
                            break;
                        }
                    }
                    if (c == null) {
                        throw new IllegalStateException(
                                "no public constructor with " + fieldOrder.length
                                        + " params on " + javaClassName);
                    }
                }
                ctor = c;
            }
            return c;
        }

        ClassWire encode(Object obj) {
            Method[] acc = accessors();
            Object[] values = new Object[fieldOrder.length];
            for (int i = 0; i < fieldOrder.length; i++) {
                try {
                    values[i] = acc[i].invoke(obj);
                } catch (ReflectiveOperationException e) {
                    throw new IllegalStateException(
                            "failed to read field " + fieldOrder[i] + "() on " + javaClassName, e);
                }
            }
            return new ClassWire(bamlFqn, fieldOrder, values, fieldDescs, typeParams);
        }

        private Method[] accessors() {
            Method[] m = accessors;
            if (m == null) {
                Class<?> cls = javaClass();
                m = new Method[fieldOrder.length];
                for (int i = 0; i < fieldOrder.length; i++) {
                    try {
                        m[i] = cls.getMethod(fieldOrder[i]);
                    } catch (NoSuchMethodException e) {
                        throw new IllegalStateException(
                                "no accessor " + fieldOrder[i] + "() on " + javaClassName, e);
                    }
                }
                accessors = m;
            }
            return m;
        }
    }

    private static final class EnumEntry {
        final String bamlFqn;
        final String javaClassName;
        final String[] javaConstants;
        final String[] wireNames;

        private final Map<String, String> constToWire;

        private volatile Map<String, Enum<?>> wireToConstant;

        EnumEntry(String bamlFqn, String javaClassName, String[] javaConstants, String[] wireNames) {
            this.bamlFqn = bamlFqn;
            this.javaClassName = javaClassName;
            this.javaConstants = javaConstants;
            this.wireNames = wireNames;
            Map<String, String> c2w = new LinkedHashMap<>();
            for (int i = 0; i < javaConstants.length; i++) {
                c2w.put(javaConstants[i], wireNames[i]);
            }
            this.constToWire = c2w;
        }

        String wireFor(String javaConstantName) {
            return constToWire.get(javaConstantName);
        }

        Enum<?> constantFor(String wireName) {
            return wireToConstant().get(wireName);
        }

        @SuppressWarnings({"unchecked", "rawtypes"})
        private Map<String, Enum<?>> wireToConstant() {
            Map<String, Enum<?>> m = wireToConstant;
            if (m == null) {
                Class<?> cls;
                try {
                    cls = Class.forName(javaClassName);
                } catch (ClassNotFoundException e) {
                    throw new IllegalStateException(
                            "generated enum not found on the classpath: " + javaClassName, e);
                }
                m = new LinkedHashMap<>();
                for (int i = 0; i < javaConstants.length; i++) {
                    Enum<?> constant = Enum.valueOf((Class) cls, javaConstants[i]);
                    m.put(wireNames[i], constant);
                }
                wireToConstant = m;
            }
            return m;
        }
    }

    private static final class UnionEntry {
        final String sealedInterfaceName;
        final BamlType[] armTokens;
        final String[] recordNames;

        private volatile Constructor<?>[] ctors;

        UnionEntry(String sealedInterfaceName, BamlType[] armTokens, String[] recordNames) {
            this.sealedInterfaceName = sealedInterfaceName;
            this.armTokens = armTokens;
            this.recordNames = recordNames;
        }

        Object instantiate(byte[] valueBytes, Object inner) {
            int idx = pickArm(valueBytes);
            if (idx < 0) {
                return null;
            }
            Constructor<?> c = constructor(idx);
            try {
                return c.newInstance(inner);
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(
                        "failed to construct union record " + recordNames[idx], e);
            }
        }

        Object instantiateSelected(BamlType selectedType, Object inner) {
            int idx = -1;
            for (int i = 0; i < armTokens.length; i++) {
                if (armTokens[i].equals(selectedType)) {
                    idx = i;
                    break;
                }
            }
            if (idx < 0) {
                throw new IllegalArgumentException(
                        "selected type " + selectedType + " is not an arm of "
                                + sealedInterfaceName);
            }
            Constructor<?> c = constructor(idx);
            try {
                return c.newInstance(inner);
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(
                        "failed to construct union record " + recordNames[idx], e);
            }
        }

        Object instantiateAt(int idx, Object inner) {
            if (idx < 0 || idx >= armTokens.length) {
                throw new IllegalArgumentException(
                        "union selected option index " + idx + " is out of range for "
                                + sealedInterfaceName);
            }
            Constructor<?> c = constructor(idx);
            try {
                return c.newInstance(inner);
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(
                        "failed to construct union record " + recordNames[idx], e);
            }
        }

        int pickArm(byte[] valueBytes) {
            for (int i = 0; i < armTokens.length; i++) {
                if (ProtoReader.armMatchesValue(armTokens[i], valueBytes)) {
                    return i;
                }
            }
            return -1;
        }

        private Constructor<?> constructor(int idx) {
            Constructor<?>[] cs = ctors;
            if (cs == null) {
                cs = new Constructor<?>[recordNames.length];
                ctors = cs;
            }
            Constructor<?> c = cs[idx];
            if (c == null) {
                c = resolveConstructor(recordNames[idx]);
                cs[idx] = c;
            }
            return c;
        }

        private static Constructor<?> resolveConstructor(String recordName) {
            Class<?> cls;
            try {
                cls = Class.forName(recordName);
            } catch (ClassNotFoundException e) {
                throw new IllegalStateException(
                        "generated union record not found on the classpath: " + recordName, e);
            }
            Constructor<?>[] all = cls.getConstructors();
            if (all.length == 1) {
                return all[0];
            }
            for (Constructor<?> cand : all) {
                if (cand.getParameterCount() == 1) {
                    return cand;
                }
            }
            throw new IllegalStateException(
                    "no single-arg constructor on union record " + recordName);
        }
    }

    private static final class TupleEntry {
        final String javaRecordName;
        final BamlType tupleType;

        private volatile Constructor<?> ctor;
        private volatile Method[] accessors;

        TupleEntry(String javaRecordName, BamlType tupleType) {
            this.javaRecordName = javaRecordName;
            this.tupleType = tupleType;
        }

        int arity() {
            return tupleType.tupleItems().size();
        }

        Object instantiate(List<Object> items) {
            if (items.size() != arity()) {
                throw new IllegalStateException(
                        "a " + tupleType + " has " + arity() + " slots, not " + items.size());
            }
            try {
                return constructor().newInstance(items.toArray());
            } catch (ReflectiveOperationException | IllegalArgumentException e) {
                throw new IllegalStateException(
                        "failed to construct " + javaRecordName + " from tuple slots", e);
            }
        }

        TupleWire encode(Object obj) {
            Method[] acc = accessors(obj.getClass());
            Object[] values = new Object[acc.length];
            for (int i = 0; i < acc.length; i++) {
                try {
                    values[i] = acc[i].invoke(obj);
                } catch (ReflectiveOperationException e) {
                    throw new IllegalStateException(
                            "failed to read slot " + i + " of " + javaRecordName, e);
                }
            }
            return new TupleWire(tupleType, values);
        }

        private Class<?> javaClass() {
            try {
                return Class.forName(javaRecordName);
            } catch (ClassNotFoundException e) {
                throw new IllegalStateException(
                        "generated tuple record not found on the classpath: " + javaRecordName, e);
            }
        }

        private Constructor<?> constructor() {
            Constructor<?> c = ctor;
            if (c == null) {
                Class<?> cls = javaClass();
                Class<?>[] types = componentTypes(cls);
                try {
                    c = cls.getConstructor(types);
                } catch (NoSuchMethodException e) {
                    throw new IllegalStateException(
                            "no canonical constructor on tuple record " + javaRecordName, e);
                }
                ctor = c;
            }
            return c;
        }

        private Method[] accessors(Class<?> cls) {
            Method[] m = accessors;
            if (m == null) {
                java.lang.reflect.RecordComponent[] components = recordComponents(cls);
                m = new Method[components.length];
                for (int i = 0; i < components.length; i++) {
                    m[i] = components[i].getAccessor();
                }
                accessors = m;
            }
            return m;
        }

        private Class<?>[] componentTypes(Class<?> cls) {
            java.lang.reflect.RecordComponent[] components = recordComponents(cls);
            Class<?>[] types = new Class<?>[components.length];
            for (int i = 0; i < components.length; i++) {
                types[i] = components[i].getType();
            }
            return types;
        }

        private java.lang.reflect.RecordComponent[] recordComponents(Class<?> cls) {
            java.lang.reflect.RecordComponent[] components = cls.getRecordComponents();
            if (components == null || components.length != arity()) {
                throw new IllegalStateException(
                        javaRecordName + " is not a record of " + arity() + " components for "
                                + tupleType);
            }
            return components;
        }
    }

    private static final class UnionRecordEntry {
        final String recordName;
        final int armIndex;

        private volatile Method valueAccessor;

        UnionRecordEntry(String recordName, int armIndex) {
            this.recordName = recordName;
            this.armIndex = armIndex;
        }

        Object inner(Object obj) {
            Method m = valueAccessor;
            if (m == null) {
                try {
                    m = obj.getClass().getMethod("value");
                } catch (NoSuchMethodException e) {
                    throw new IllegalStateException(
                            "no value() accessor on union record " + recordName, e);
                }
                valueAccessor = m;
            }
            try {
                return m.invoke(obj);
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(
                        "failed to read value() on union record " + recordName, e);
            }
        }
    }
}
