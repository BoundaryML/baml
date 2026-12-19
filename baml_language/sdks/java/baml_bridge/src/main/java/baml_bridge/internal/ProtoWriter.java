package baml_bridge.internal;

import baml_bridge.BamlType;
import baml_bridge.BamlTypes;
import baml_bridge.TypeRegistry;

import java.math.BigInteger;
import java.util.List;
import java.util.Map;

public final class ProtoWriter {
    private static final int CALL_ARGS_KWARGS = 1;
    private static final int CALL_ARGS_CALL_ID = 2;
    private static final int CALL_ARGS_TYPE_ARGS = 3;
    private static final int CALL_ARGS_FUNCTION_NAME = 4;
    private static final int CALL_ARGS_FUNCTION_HANDLE = 5;

    private static final int TY_ARG_TYPE_VAR = 1;
    private static final int TY_ARG_TYPE_VALUE = 2;

    private static final int MAP_ENTRY_STRING_KEY = 1;
    private static final int MAP_ENTRY_VALUE = 6;

    private static final int IV_VALUE_TYPE = 1;
    private static final int IV_STRING = 2;
    private static final int IV_INT = 3;
    private static final int IV_FLOAT = 4;
    private static final int IV_BOOL = 5;
    private static final int IV_LIST = 6;
    private static final int IV_MAP = 7;
    private static final int IV_CLASS = 8;
    private static final int IV_ENUM = 9;
    private static final int IV_HANDLE = 10;
    private static final int IV_UINT8ARRAY = 11;
    private static final int IV_BIGINT = 12;
    private static final int IV_TY_VALUE = 13;
    private static final int IV_MEDIA = 15;
    private static final int IV_PROMPT_AST = 16;

    private static final int HANDLE_KEY = 1;
    private static final int HANDLE_TYPE = 2;

    private static final int HOST_VALUE_CALLABLE = 15;

    private static final int MEDIA_KIND = 1;
    private static final int MEDIA_MIME_TYPE = 2;
    private static final int MEDIA_URL = 3;
    private static final int MEDIA_BASE64 = 4;
    private static final int MEDIA_FILE_CONTENT = 6;
    private static final int FILE_CONTENT_NAME = 1;
    private static final int FILE_CONTENT_BASE64 = 2;

    private static final int LIST_VALUES = 1;
    private static final int MAP_ENTRIES = 1;

    private static final int CLASS_FIELDS = 2;
    private static final int TY_CLASS = 2;
    private static final int TY_CLASS_NAME = 1;
    private static final int TY_CLASS_TYPE_ARGS = 2;
    private static final int ENUM_NAME = 1;
    private static final int ENUM_VALUE = 2;

    static final int MAX_VALUE_NESTING = WireDepth.WIRE_NESTING_LIMIT / 2;

    private ProtoWriter() {}

    public static byte[] encodeCallFunctionArgs(String[] names, Object[] args, long callId) {
        return encodeCallFunctionArgs(names, args, callId, null);
    }

    public static byte[] encodeCallFunctionArgs(
            String[] names, Object[] args, long callId, BamlTypes typeArgs) {
        WireWriter invocation = new WireWriter();
        invocation.writeInt64(4, InvocationFrames.currentState()); invocation.writeInt64(5, callId);
        return encodeCallFunctionArgs(names, args, callId, typeArgs, invocation.toByteArray());
    }
    public static byte[] encodeCallFunctionArgs(String[] names, Object[] args, long callId, BamlTypes typeArgs, byte[] preparedInvocation) {
        if (names.length != args.length) {
            throw new IllegalArgumentException(
                    "names/args length mismatch: " + names.length + " vs " + args.length);
        }
        WireWriter w = new WireWriter();
        for (int i = 0; i < names.length; i++) {
            Object arg = bindTypeArgs(args[i], typeArgs);
            WireWriter entry = new WireWriter();
            entry.writeString(MAP_ENTRY_STRING_KEY, names[i]);
            if (arg != null) {
                try {
                    entry.writeMessage(MAP_ENTRY_VALUE, encodeRoot(arg, null, WireDepth.Root.ARGUMENT));
                } catch (UnsupportedInboundTypeException | WireFaultException e) {
                    throw new IllegalArgumentException(
                            "cannot encode argument '" + names[i] + "': " + e.getMessage(), e);
                }
            }
            w.writeMessage(CALL_ARGS_KWARGS, entry.toByteArray());
        }
        w.writeInt64(CALL_ARGS_CALL_ID, callId);
        w.writeMessage(6, preparedInvocation);
        if (typeArgs != null && !typeArgs.isEmpty()) {
            for (Map.Entry<String, BamlType> binding : typeArgs.bindings()) {
                w.writeMessage(CALL_ARGS_TYPE_ARGS, encodeTypeArg(binding.getKey(), binding.getValue()));
            }
        }
        return w.toByteArray();
    }

    public static byte[] encodeNamedCallFunctionArgs(
            String functionName,
            String[] names,
            Object[] args,
            long callId,
            BamlTypes typeArgs) {
        return encodeNamedCallFunctionArgs(functionName, names, args, callId, typeArgs, null);
    }
    public static byte[] encodeNamedCallFunctionArgs(String functionName, String[] names, Object[] args, long callId, BamlTypes typeArgs, byte[] preparedInvocation) {
        WireWriter w = new WireWriter();
        w.writeRawBytes(preparedInvocation == null ? encodeCallFunctionArgs(names, args, callId, typeArgs) : encodeCallFunctionArgs(names, args, callId, typeArgs, preparedInvocation));
        w.writeString(CALL_ARGS_FUNCTION_NAME, functionName);
        return w.toByteArray();
    }

    public static byte[] encodeHandleCallFunctionArgs(
            long functionHandle, String[] names, Object[] args, long callId) {
        return encodeHandleCallFunctionArgs(functionHandle, names, args, callId, null);
    }
    public static byte[] encodeHandleCallFunctionArgs(long functionHandle, String[] names, Object[] args, long callId, byte[] preparedInvocation) {
        if (functionHandle <= 0) {
            throw new IllegalArgumentException("function handle must be positive");
        }
        WireWriter w = new WireWriter();
        w.writeRawBytes(preparedInvocation == null ? encodeCallFunctionArgs(names, args, callId, null) : encodeCallFunctionArgs(names, args, callId, null, preparedInvocation));
        w.writeInt64(CALL_ARGS_FUNCTION_HANDLE, functionHandle);
        return w.toByteArray();
    }

    private static Object bindTypeArgs(Object arg, BamlTypes typeArgs) {
        if (typeArgs == null || typeArgs.isEmpty()) {
            return arg;
        }
        if (arg instanceof baml_bridge.BamlTypedValue typed) {
            return new baml_bridge.BamlTypedValue(typed.value(), typed.type().substitute(typeArgs.asMap()));
        }
        if (arg instanceof baml_bridge.BamlTypedCallable typed) {
            return new baml_bridge.BamlTypedCallable(typed.callable(), typed.functionType().substitute(typeArgs.asMap()));
        }
        return arg;
    }

    private static byte[] encodeTypeArg(String typeVar, BamlType type) {
        WireWriter arg = new WireWriter();
        arg.writeString(TY_ARG_TYPE_VAR, typeVar);
        arg.writeMessage(TY_ARG_TYPE_VALUE, type.toWireTy());
        return arg.toByteArray();
    }

    private static byte[] encodeMapEntry(
            String key, Object value, BamlType contextualType, int nesting) {
        WireWriter entry = new WireWriter();
        entry.writeString(MAP_ENTRY_STRING_KEY, key);
        if (value != null) {
            entry.writeMessage(MAP_ENTRY_VALUE, encodeInboundValue(value, contextualType, nesting));
        }
        return entry.toByteArray();
    }

    public static byte[] encodeInboundValue(Object value) {
        return encodeInboundValue(value, null, 0);
    }

    public static byte[] encodeResult(Object value, BamlType slot) {
        return encodeRoot(value, slot, WireDepth.Root.RESULT);
    }

    private static byte[] encodeRoot(Object value, BamlType slot, WireDepth.Root root) {
        byte[] encoded = encodeInboundValue(value, slot, 0);
        if (!root.admits(WireDepth.inboundValueDepth(encoded))) {
            throw tooDeep();
        }
        return encoded;
    }

    private static byte[] encodeInboundValue(Object value, BamlType contextualType, int nesting) {
        assert nesting >= 0 && nesting <= MAX_VALUE_NESTING : nesting;
        if (value instanceof baml_bridge.BamlTypedValue typed) {
            return encodeInboundValue(typed.value(), typed.type(), nesting);
        }
        WireWriter w = new WireWriter();
        if (value == null) {
            return w.toByteArray();
        }
        while (contextualType != null && contextualType.kind() == BamlType.Kind.OPTIONAL) {
            contextualType = contextualType.optionalInner();
        }
        if (contextualType != null
                && contextualType.kind() == BamlType.Kind.UNION
                && (value instanceof baml_bridge.BamlUnion || TypeRegistry.isUnionRecord(value))) {
            int arm = value instanceof baml_bridge.BamlUnion
                    ? genericUnionArmIndex(value)
                    : TypeRegistry.unionRecordArmIndex(value);
            List<BamlType> options = contextualType.unionOptions();
            if (arm < 0 || arm >= options.size()) {
                throw new IllegalArgumentException(
                        "Java union arm index " + arm + " is out of range for " + contextualType);
            }
            BamlType selected = options.get(arm);
            Object inner = value instanceof baml_bridge.BamlUnion
                    ? unwrapGenericUnion(value)
                    : TypeRegistry.unionRecordInner(value);
            return encodeInboundValue(inner, selected, nesting);
        }
        BamlType statedType = null;
        baml_bridge.BamlHandle returnedHandle =
                value != null && java.lang.reflect.Proxy.isProxyClass(value.getClass())
                        ? baml_bridge.BamlFfi.bamlClosureHandle(value)
                        : null;
        if (returnedHandle != null) {
            return encodeInboundValue(returnedHandle, contextualType, nesting);
        }
        TypeRegistry.TupleWire tupleRecord = TypeRegistry.tupleWire(value);
        BamlType listTuple = tupleRecord == null && value instanceof List<?> items
                ? tupleSlot(contextualType, items.size())
                : null;
        if (value instanceof Boolean b) {
            w.writeBool(IV_BOOL, b);
        } else if (value instanceof Long l) {
            w.writeInt64(IV_INT, l);
        } else if (value instanceof Integer || value instanceof Short || value instanceof Byte) {
            w.writeInt64(IV_INT, ((Number) value).longValue());
        } else if (value instanceof BigInteger bi) {
            w.writeString(IV_BIGINT, bi.toString(16));
        } else if (value instanceof Double d) {
            w.writeDouble(IV_FLOAT, d);
        } else if (value instanceof Float f) {
            w.writeDouble(IV_FLOAT, f.doubleValue());
        } else if (value instanceof String s) {
            w.writeString(IV_STRING, s);
        } else if (value instanceof byte[] bytes) {
            w.writeBytes(IV_UINT8ARRAY, bytes);
        } else if (tupleRecord != null) {
            w.writeMessage(
                    IV_LIST, encodeTupleItems(tupleRecord.items, tupleRecord.type, enterLevel(nesting)));
            statedType = tupleRecord.type;
        } else if (listTuple != null) {
            List<?> list = (List<?>) value;
            w.writeMessage(IV_LIST, encodeTupleItems(list.toArray(), listTuple, enterLevel(nesting)));
            statedType = isExact(listTuple) ? listTuple : stateTupleNatural(list, listTuple, nesting);
        } else if (value instanceof List<?> list) {
            BamlType slot = containerSlot(contextualType, BamlType.Kind.LIST, list.isEmpty());
            w.writeMessage(
                    IV_LIST,
                    encodeList(list, slot == null ? null : slot.listItem(), enterLevel(nesting)));
            statedType = slot != null && isExact(slot)
                    ? slot
                    : stateNatural(naturalType(list, nesting), contextualType);
        } else if (value instanceof Map<?, ?> map) {
            BamlType slot = containerSlot(contextualType, BamlType.Kind.MAP, map.isEmpty());
            w.writeMessage(
                    IV_MAP,
                    encodeMap(map, slot == null ? null : slot.mapValue(), enterLevel(nesting)));
            statedType = slot != null && isExact(slot)
                    ? slot
                    : stateNatural(naturalType(map, nesting), contextualType);
        } else if (value instanceof Enum<?> constant) {
            TypeRegistry.EnumWire ew = TypeRegistry.enumWire(constant);
            if (ew == null) {
                throw unsupported(value);
            }
            w.writeMessage(IV_ENUM, encodeEnum(ew));
        } else if (value instanceof baml_bridge.BamlMedia media) {
            w.writeMessage(IV_MEDIA, encodeMedia(media));
        } else if (value instanceof baml_bridge.BamlPrompt prompt) {
            w.writeMessage(IV_PROMPT_AST, prompt.bamlWireCopy());
        } else if (value instanceof baml_bridge.BamlFunctionSpec<?> spec) {
            return encodeInboundValue(spec.bamlHandle(), contextualType, nesting);
        } else if (value instanceof baml_bridge.BamlStream stream) {
            return encodeInboundValue(stream.bamlHandle(), contextualType, nesting);
        } else if (value instanceof baml_bridge.BamlOpaque opaque) {
            return encodeInboundValue(opaque.bamlHandle(), contextualType, nesting);
        } else if (value instanceof baml_bridge.BamlHandle handle) {
            WireWriter handleMsg = new WireWriter();
            handleMsg.writeInt64(HANDLE_KEY, handle.cloneKeyForWire());
            handleMsg.writeInt64(HANDLE_TYPE, handle.handleType());
            w.writeMessage(IV_HANDLE, handleMsg.toByteArray());
        } else if (value instanceof BamlType type) {
            if (!type.isStatable()) {
                throw new UnsupportedInboundTypeException(
                        "the type value " + type + " names nothing the engine could resolve");
            }
            w.writeMessage(IV_TY_VALUE, type.toWireTy());
        } else if (value instanceof baml_bridge.BamlUnion) {
            return encodeInboundValue(unwrapGenericUnion(value), contextualType, nesting);
        } else if (TypeRegistry.isUnionRecord(value)) {
            return encodeInboundValue(TypeRegistry.unionRecordInner(value), contextualType, nesting);
        } else if (isHostCallable(value)) {
            BamlType functionType = value instanceof baml_bridge.BamlTypedCallable typed
                    ? typed.functionType()
                    : contextualType != null && contextualType.kind() == BamlType.Kind.FUNCTION
                            ? contextualType
                            : null;
            if (functionType == null) {
                throw new UnsupportedInboundTypeException(
                        "a callable has no type of its own; declare the slot as a function type");
            }
            if (value instanceof baml_bridge.BamlTypedCallable typed && HostAdapter.of(typed.callable()) == null) {
                throw unsupported(typed.callable());
            }
            if (!isExact(functionType)) {
                throw new UnsupportedInboundTypeException(
                        "a callable's type " + functionType + " is not fully bound; pass the "
                                + "call's type arguments explicitly");
            }
            w.writeMessage(IV_VALUE_TYPE, functionType.toWireTy());
            long key = baml_bridge.HostCalls.registerCallable(
                    value instanceof baml_bridge.BamlTypedCallable typed
                            ? typed
                            : new baml_bridge.BamlTypedCallable(value, functionType));
            WireWriter handleMsg = new WireWriter();
            handleMsg.writeInt64(HANDLE_KEY, key);
            handleMsg.writeInt64(HANDLE_TYPE, HOST_VALUE_CALLABLE);
            w.writeMessage(IV_HANDLE, handleMsg.toByteArray());
        } else {
            TypeRegistry.ClassWire cw = TypeRegistry.classWire(value);
            if (cw == null) {
                throw unsupported(value);
            }
            List<BamlType> typeArgs;
            if (contextualType != null
                    && contextualType.kind() == BamlType.Kind.CLASS
                    && isExact(contextualType)) {
                if (!cw.fqn.equals(contextualType.fqn())) {
                    throw new UnsupportedInboundTypeException(
                            "a " + cw.fqn + " instance is not a " + contextualType);
                }
                List<BamlType> bound = TypeRegistry.typeArgsOf(value);
                typeArgs = bound.isEmpty() ? contextualType.classTypeArgs() : bound;
            } else {
                typeArgs = instanceTypeArgs(value, cw, nesting);
            }
            writeClassType(w, cw.fqn, typeArgs);
            w.writeMessage(IV_CLASS, encodeClass(cw, typeArgs, enterLevel(nesting)));
        }
        if (statedType != null && isExact(statedType)) {
            WireWriter stated = new WireWriter();
            stated.writeMessage(IV_VALUE_TYPE, statedType.toWireTy());
            stated.writeRawBytes(w.toByteArray());
            return stated.toByteArray();
        }
        return w.toByteArray();
    }

    private static BamlType containerSlot(BamlType contextualType, BamlType.Kind shape, boolean empty) {
        if (contextualType == null) {
            return null;
        }
        java.util.LinkedHashSet<BamlType> shaped = new java.util.LinkedHashSet<>();
        boolean open = collectMembers(contextualType, shape, shaped, new java.util.HashSet<>());
        if (shaped.size() == 1) {
            return empty || !open ? shaped.iterator().next() : null;
        }
        if (shaped.size() > 1 && empty) {
            throw new IllegalArgumentException(
                    "an empty " + (shape == BamlType.Kind.LIST ? "list" : "map")
                            + " is ambiguous under " + contextualType + ": it fits each of "
                            + shaped + "; pass it typed as one of them");
        }
        return null;
    }

    private static BamlType tupleSlot(BamlType contextualType, int size) {
        if (contextualType == null) {
            return null;
        }
        java.util.LinkedHashSet<BamlType> tuples = new java.util.LinkedHashSet<>();
        boolean open = collectMembers(contextualType, BamlType.Kind.TUPLE, tuples, new java.util.HashSet<>());
        if (tuples.isEmpty()) {
            return null;
        }
        java.util.LinkedHashSet<BamlType> lists = new java.util.LinkedHashSet<>();
        collectMembers(contextualType, BamlType.Kind.LIST, lists, new java.util.HashSet<>());
        if (!lists.isEmpty() || open) {
            return null;
        }
        List<BamlType> fitting = tuples.stream()
                .filter(tuple -> tuple.tupleItems().size() == size)
                .toList();
        if (fitting.size() == 1) {
            return fitting.get(0);
        }
        if (fitting.isEmpty()) {
            throw new IllegalArgumentException(
                    "a list of " + size + " items is not a value of " + contextualType
                            + ": a tuple takes exactly one item per slot");
        }
        throw new IllegalArgumentException(
                "a list of " + size + " items is ambiguous under " + contextualType
                        + ": it could be each of " + fitting + "; pass a generated tuple record");
    }

    private static byte[] encodeTupleItems(Object[] items, BamlType tupleType, int nesting) {
        List<BamlType> slots = tupleType.tupleItems();
        if (items.length != slots.size()) {
            throw new IllegalArgumentException(
                    "a " + tupleType + " has " + slots.size() + " slots, not " + items.length);
        }
        WireWriter w = new WireWriter();
        for (int i = 0; i < items.length; i++) {
            w.writeMessage(LIST_VALUES, encodeInboundValue(items[i], slots.get(i), nesting));
        }
        return w.toByteArray();
    }

    private static BamlType stateTupleNatural(List<?> items, BamlType tupleType, int nesting) {
        List<BamlType> slots = tupleType.tupleItems();
        BamlType[] stated = new BamlType[slots.size()];
        for (int i = 0; i < stated.length; i++) {
            BamlType slot = slots.get(i);
            Object item = items.get(i);
            stated[i] = isExact(slot)
                    ? slot
                    : item == null ? BamlType.NULL : stateNatural(naturalType(item, enterLevel(nesting)), slot);
        }
        return BamlType.tuple(stated);
    }

    private static boolean collectMembers(
            BamlType type,
            BamlType.Kind shape,
            java.util.Set<BamlType> shaped,
            java.util.Set<BamlType> seenAliases) {
        if (type.kind() == shape) {
            shaped.add(type);
            return false;
        }
        return switch (type.kind()) {
            case OPTIONAL -> collectMembers(type.optionalInner(), shape, shaped, seenAliases);
            case UNION -> {
                boolean open = false;
                for (BamlType option : type.unionOptions()) {
                    open |= collectMembers(option, shape, shaped, seenAliases);
                }
                yield open;
            }
            case TYPE_ALIAS -> seenAliases.add(type)
                    && collectMembers(TypeRegistry.aliasBody(type), shape, shaped, seenAliases);
            case TYPEVAR, UNKNOWN, INTERFACE -> true;
            case PRIMITIVE, CLASS, ENUM, LIST, MAP, TUPLE, LITERAL, FUNCTION, ENUM_VARIANT, MEDIA,
                    NEVER, PROMPT_AST, TYPE, OPAQUE -> false;
        };
    }

    private static boolean isExact(BamlType type) {
        return type.isStatable();
    }

    private static BamlType stateNatural(BamlType natural, BamlType contextualType) {
        if (!mentionsHole(natural)) {
            return natural;
        }
        String var = contextualType == null ? null : firstTypeVar(contextualType);
        if (var == null) {
            return holesToUnknown(natural);
        }
        throw new IllegalArgumentException(
                "BAML could not infer a type for `" + var
                        + "` from the value; pass the call's type arguments");
    }

    private static boolean mentionsHole(BamlType type) {
        return switch (type.kind()) {
            case NEVER, OPAQUE -> true;
            case OPTIONAL -> type.optionalInner().kind() != BamlType.Kind.NEVER && mentionsHole(type.optionalInner());
            case LIST -> mentionsHole(type.listItem());
            case MAP -> mentionsHole(type.mapKey()) || mentionsHole(type.mapValue());
            case UNION -> type.unionOptions().stream().anyMatch(ProtoWriter::mentionsHole);
            case TUPLE -> type.tupleItems().stream().anyMatch(ProtoWriter::mentionsHole);
            case CLASS -> type.classTypeArgs().stream().anyMatch(ProtoWriter::mentionsHole);
            case PRIMITIVE, ENUM, LITERAL, TYPE_ALIAS, FUNCTION, ENUM_VARIANT, MEDIA, INTERFACE,
                    PROMPT_AST, TYPE, TYPEVAR, UNKNOWN -> false;
        };
    }

    private static BamlType holesToUnknown(BamlType type) {
        return switch (type.kind()) {
            case NEVER, OPAQUE -> BamlType.UNKNOWN;
            case OPTIONAL -> type.optionalInner().kind() == BamlType.Kind.NEVER
                    ? type
                    : BamlType.optional(holesToUnknown(type.optionalInner()));
            case LIST -> BamlType.list(holesToUnknown(type.listItem()));
            case MAP -> BamlType.map(holesToUnknown(type.mapKey()), holesToUnknown(type.mapValue()));
            case UNION -> BamlType.union(
                    type.unionOptions().stream().map(ProtoWriter::holesToUnknown).toArray(BamlType[]::new));
            case TUPLE -> BamlType.tuple(
                    type.tupleItems().stream().map(ProtoWriter::holesToUnknown).toArray(BamlType[]::new));
            case CLASS -> BamlType.classByFqn(
                    type.fqn(),
                    type.classTypeArgs().stream().map(ProtoWriter::holesToUnknown).toArray(BamlType[]::new));
            case PRIMITIVE, ENUM, LITERAL, TYPE_ALIAS, FUNCTION, ENUM_VARIANT, MEDIA, INTERFACE,
                    PROMPT_AST, TYPE, TYPEVAR, UNKNOWN -> type;
        };
    }

    private static String firstTypeVar(BamlType type) {
        return switch (type.kind()) {
            case TYPEVAR -> type.fqn();
            case OPTIONAL -> firstTypeVar(type.optionalInner());
            case LIST -> firstTypeVar(type.listItem());
            case MAP -> {
                String key = firstTypeVar(type.mapKey());
                yield key != null ? key : firstTypeVar(type.mapValue());
            }
            case UNION -> type.unionOptions().stream().map(ProtoWriter::firstTypeVar)
                    .filter(java.util.Objects::nonNull).findFirst().orElse(null);
            case TUPLE -> type.tupleItems().stream().map(ProtoWriter::firstTypeVar)
                    .filter(java.util.Objects::nonNull).findFirst().orElse(null);
            case CLASS -> type.classTypeArgs().stream().map(ProtoWriter::firstTypeVar)
                    .filter(java.util.Objects::nonNull).findFirst().orElse(null);
            default -> null;
        };
    }

    private static BamlType naturalType(Object value, int nesting) {
        if (value instanceof baml_bridge.BamlTypedValue typed) {
            return typed.type();
        }
        if (value instanceof Boolean) {
            return BamlType.BOOL;
        }
        if (value instanceof Long || value instanceof Integer || value instanceof Short || value instanceof Byte) {
            return BamlType.INT;
        }
        if (value instanceof BigInteger) {
            return BamlType.BIGINT;
        }
        if (value instanceof Double || value instanceof Float) {
            return BamlType.FLOAT;
        }
        if (value instanceof String) {
            return BamlType.STRING;
        }
        if (value instanceof byte[]) {
            return BamlType.BYTES;
        }
        TypeRegistry.TupleWire tuple = TypeRegistry.tupleWire(value);
        if (tuple != null) {
            return tuple.type;
        }
        if (value instanceof List<?> list) {
            return BamlType.list(naturalElementType(list, enterLevel(nesting)));
        }
        if (value instanceof Map<?, ?> map) {
            return BamlType.map(BamlType.STRING, naturalElementType(map.values(), enterLevel(nesting)));
        }
        if (value instanceof Enum<?> constant) {
            if (TypeRegistry.enumWire(constant) == null) {
                throw unsupported(value);
            }
            return BamlType.of(constant.getDeclaringClass());
        }
        if (value instanceof baml_bridge.BamlMedia media) {
            return BamlType.media(mediaTypeKind(media));
        }
        if (value instanceof baml_bridge.BamlPrompt) {
            return BamlType.PROMPT_AST;
        }
        if (value instanceof BamlType) {
            return BamlType.TYPE;
        }
        if (value instanceof baml_bridge.BamlHandle
                || value instanceof baml_bridge.BamlOpaque
                || value instanceof baml_bridge.BamlStream
                || value instanceof baml_bridge.BamlFunctionSpec<?>
                || (java.lang.reflect.Proxy.isProxyClass(value.getClass())
                        && baml_bridge.BamlFfi.bamlClosureHandle(value) != null)) {
            return BamlType.OPAQUE;
        }
        if (value instanceof baml_bridge.BamlUnion) {
            return naturalType(unwrapGenericUnion(value), nesting);
        }
        if (TypeRegistry.isUnionRecord(value)) {
            String alias = TypeRegistry.unionAliasFqn(value);
            return alias != null ? BamlType.typeAlias(alias) : naturalType(TypeRegistry.unionRecordInner(value), nesting);
        }
        TypeRegistry.ClassWire cw = TypeRegistry.classWire(value);
        if (cw != null) {
            return BamlType.classByFqn(cw.fqn, instanceTypeArgs(value, cw, nesting).toArray(new BamlType[0]));
        }
        throw unsupported(value);
    }

    private static List<BamlType> instanceTypeArgs(
            Object value, TypeRegistry.ClassWire cw, int nesting) {
        List<BamlType> bound = TypeRegistry.typeArgsOf(value);
        if (!bound.isEmpty() || cw.typeParams == null || cw.typeParams.length == 0) {
            return bound;
        }
        Map<String, BamlType> bindings = new java.util.HashMap<>();
        if (cw.fieldDescs != null) {
            for (int i = 0; i < cw.fieldNames.length; i++) {
                BamlType desc = cw.fieldDescs[i];
                Object fieldValue = cw.fieldValues[i];
                if (desc == null || fieldValue == null) {
                    continue;
                }
                unify(desc, naturalType(fieldValue, enterLevel(nesting)), bindings);
            }
        }
        List<BamlType> solved = new java.util.ArrayList<>(cw.typeParams.length);
        for (String param : cw.typeParams) {
            BamlType binding = bindings.get(param);
            if (binding == null) {
                throw new IllegalArgumentException(
                        "the fields of this " + cw.fqn + " do not determine its type argument `"
                                + param + "`; pass the call's type arguments");
            }
            solved.add(binding);
        }
        return solved;
    }

    private static void unify(BamlType desc, BamlType natural, Map<String, BamlType> bindings) {
        switch (desc.kind()) {
            case TYPEVAR -> {
                if (mentionsHole(natural)) {
                    return;
                }
                BamlType bound = bindings.putIfAbsent(desc.fqn(), natural);
                if (bound != null && !bound.equals(natural)) {
                    throw new IllegalArgumentException(
                            "the fields of this instance disagree about its type argument `"
                                    + desc.fqn() + "`: " + bound + " and " + natural);
                }
            }
            case OPTIONAL -> unify(
                    desc.optionalInner(),
                    natural.kind() == BamlType.Kind.OPTIONAL ? natural.optionalInner() : natural,
                    bindings);
            case LIST -> {
                if (natural.kind() == BamlType.Kind.LIST) {
                    unify(desc.listItem(), natural.listItem(), bindings);
                }
            }
            case MAP -> {
                if (natural.kind() == BamlType.Kind.MAP) {
                    unify(desc.mapKey(), natural.mapKey(), bindings);
                    unify(desc.mapValue(), natural.mapValue(), bindings);
                }
            }
            case TUPLE -> {
                if (natural.kind() == BamlType.Kind.TUPLE
                        && desc.tupleItems().size() == natural.tupleItems().size()) {
                    for (int i = 0; i < desc.tupleItems().size(); i++) {
                        unify(desc.tupleItems().get(i), natural.tupleItems().get(i), bindings);
                    }
                }
            }
            case CLASS -> {
                if (natural.kind() == BamlType.Kind.CLASS
                        && java.util.Objects.equals(desc.fqn(), natural.fqn())
                        && desc.classTypeArgs().size() == natural.classTypeArgs().size()) {
                    for (int i = 0; i < desc.classTypeArgs().size(); i++) {
                        unify(desc.classTypeArgs().get(i), natural.classTypeArgs().get(i), bindings);
                    }
                }
            }
            default -> {
            }
        }
    }

    private static BamlType naturalElementType(java.util.Collection<?> elements, int nesting) {
        java.util.LinkedHashSet<BamlType> types = new java.util.LinkedHashSet<>();
        boolean nullable = false;
        for (Object element : elements) {
            if (element == null) {
                nullable = true;
                continue;
            }
            types.add(naturalType(element, nesting));
        }
        BamlType item;
        if (types.isEmpty()) {
            item = BamlType.NEVER;
        } else if (types.size() == 1) {
            item = types.iterator().next();
        } else {
            item = BamlType.union(types.toArray(new BamlType[0]));
        }
        return nullable ? BamlType.optional(item) : item;
    }

    private static int genericUnionArmIndex(Object value) {
        String simpleName = value.getClass().getSimpleName();
        if (!simpleName.startsWith("Arm")) {
            return -1;
        }
        try {
            return Integer.parseInt(simpleName.substring(3));
        } catch (NumberFormatException e) {
            return -1;
        }
    }

    private static byte[] encodeClass(
            TypeRegistry.ClassWire cw, List<BamlType> typeArgs, int nesting) {
        Map<String, BamlType> bindings = Map.of();
        if (cw.typeParams != null && typeArgs.size() == cw.typeParams.length) {
            bindings = new java.util.HashMap<>();
            for (int i = 0; i < cw.typeParams.length; i++) {
                bindings.put(cw.typeParams[i], typeArgs.get(i));
            }
        }
        WireWriter w = new WireWriter();
        for (int i = 0; i < cw.fieldNames.length; i++) {
            BamlType fieldDesc = cw.fieldDescs == null ? null : cw.fieldDescs[i];
            if (fieldDesc != null && !bindings.isEmpty()) {
                fieldDesc = fieldDesc.substitute(bindings);
            }
            w.writeMessage(
                    CLASS_FIELDS,
                    encodeMapEntry(cw.fieldNames[i], cw.fieldValues[i], fieldDesc, nesting));
        }
        return w.toByteArray();
    }

    private static void writeClassType(WireWriter value, String fqn, List<BamlType> typeArgs) {
        WireWriter classTy = new WireWriter();
        classTy.writeString(TY_CLASS_NAME, fqn);
        for (BamlType arg : typeArgs) {
            classTy.writeMessage(TY_CLASS_TYPE_ARGS, arg.toWireTy());
        }
        WireWriter ty = new WireWriter();
        ty.writeMessage(TY_CLASS, classTy.toByteArray());
        value.writeMessage(IV_VALUE_TYPE, ty.toByteArray());
    }

    private static byte[] encodeMedia(baml_bridge.BamlMedia media) {
        int kind = switch (mediaTypeKind(media)) {
            case MEDIA_TY_IMAGE -> 1;
            case MEDIA_TY_AUDIO -> 2;
            case MEDIA_TY_PDF -> 3;
            case MEDIA_TY_VIDEO -> 4;
            default -> throw new IllegalStateException("unreachable media type kind");
        };
        baml_bridge.BamlHandle handle = media.bamlHandle();
        WireWriter w = new WireWriter();
        w.writeInt64(MEDIA_KIND, kind);
        String mimeType = handle.mediaMimeType();
        if (mimeType != null) {
            w.writeString(MEDIA_MIME_TYPE, mimeType);
        }
        String url = handle.mediaUrl();
        String name = handle.mediaName();
        if (url != null) {
            w.writeString(MEDIA_URL, url);
        } else if (name != null) {
            WireWriter content = new WireWriter();
            content.writeString(FILE_CONTENT_NAME, name);
            content.writeString(FILE_CONTENT_BASE64, handle.mediaBase64());
            w.writeMessage(MEDIA_FILE_CONTENT, content.toByteArray());
        } else {
            w.writeString(MEDIA_BASE64, handle.mediaBase64());
        }
        return w.toByteArray();
    }

    private static final int MEDIA_TY_IMAGE = 1;
    private static final int MEDIA_TY_AUDIO = 2;
    private static final int MEDIA_TY_VIDEO = 3;
    private static final int MEDIA_TY_PDF = 4;

    private static int mediaTypeKind(baml_bridge.BamlMedia media) {
        return switch (media.bamlFqn()) {
            case "baml.media.Image" -> MEDIA_TY_IMAGE;
            case "baml.media.Audio" -> MEDIA_TY_AUDIO;
            case "baml.media.Video" -> MEDIA_TY_VIDEO;
            case "baml.media.Pdf" -> MEDIA_TY_PDF;
            default -> throw new IllegalArgumentException("unknown BAML media type " + media.bamlFqn());
        };
    }

    private static byte[] encodeEnum(TypeRegistry.EnumWire ew) {
        WireWriter w = new WireWriter();
        w.writeString(ENUM_NAME, ew.fqn);
        w.writeString(ENUM_VALUE, ew.wireName);
        return w.toByteArray();
    }

    static final class UnsupportedInboundTypeException extends IllegalArgumentException {
        private static final long serialVersionUID = 1L;

        UnsupportedInboundTypeException(String reason) {
            super(reason);
        }
    }

    public static final class WireFaultException extends RuntimeException {
        private static final long serialVersionUID = 1L;

        public WireFaultException(String reason, Throwable cause) {
            super(reason, cause);
        }
    }

    private static WireFaultException tooDeep() {
        return new WireFaultException(
                "the value is nested too deeply: the wire carries "
                        + WireDepth.WIRE_NESTING_LIMIT + " nested messages",
                null);
    }

    private static int enterLevel(int nesting) {
        if (nesting >= MAX_VALUE_NESTING) {
            throw tooDeep();
        }
        return nesting + 1;
    }

    private static UnsupportedInboundTypeException unsupported(Object value) {
        return new UnsupportedInboundTypeException(
                "unsupported Java type " + value.getClass().getName());
    }


    private static Object unwrapGenericUnion(Object value) {
        try {
            return value.getClass().getMethod("value").invoke(value);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(
                    "BamlUnion arm record without a value() accessor: " + value.getClass(), e);
        }
    }

    private static byte[] encodeList(List<?> list, BamlType itemType, int nesting) {
        WireWriter w = new WireWriter();
        for (Object item : list) {
            w.writeMessage(LIST_VALUES, encodeInboundValue(item, itemType, nesting));
        }
        return w.toByteArray();
    }

    private static byte[] encodeMap(Map<?, ?> map, BamlType valueType, int nesting) {
        WireWriter w = new WireWriter();
        for (Map.Entry<?, ?> e : map.entrySet()) {
            w.writeMessage(
                    MAP_ENTRIES,
                    encodeMapEntry(String.valueOf(e.getKey()), e.getValue(), valueType, nesting));
        }
        return w.toByteArray();
    }

    private static boolean isHostCallable(Object value) {
        return value instanceof baml_bridge.BamlTypedCallable || HostAdapter.of(value) != null;
    }

    private static final int HCC_RETURNED = 1;
    private static final int HCC_THROWN = 2;
    private static final int HCC_RAISED = 3;
    private static final int HCC_CONTRACT_VIOLATION = 4;
    private static final int HCC_BRIDGE_FAILURE = 5;
    private static final int HE_MESSAGE = 1;
    private static final int HE_CLASS_NAME = 2;
    private static final int HE_LANGUAGE = 3;
    private static final int HE_TRACEBACK = 4;
    private static final int HE_HANDLE = 5;

    public static byte[] hostCallReturned(byte[] inboundValue) {
        WireWriter w = new WireWriter();
        w.writeMessage(HCC_RETURNED, inboundValue);
        return w.toByteArray();
    }

    public static byte[] hostCallThrown(byte[] inboundValue) {
        WireWriter w = new WireWriter();
        w.writeMessage(HCC_THROWN, inboundValue);
        return w.toByteArray();
    }

    public static byte[] hostCallRaised(String className, String message, String traceback, long handleKey) {
        WireWriter exception = new WireWriter();
        exception.writeString(HE_MESSAGE, message);
        exception.writeString(HE_CLASS_NAME, className);
        exception.writeString(HE_LANGUAGE, "java");
        if (traceback != null) exception.writeString(HE_TRACEBACK, traceback);
        exception.writeInt64(HE_HANDLE, handleKey);
        WireWriter w = new WireWriter();
        w.writeMessage(HCC_RAISED, exception.toByteArray());
        return w.toByteArray();
    }

    public static byte[] hostCallContractViolation(String message) {
        WireWriter w = new WireWriter();
        w.writeString(HCC_CONTRACT_VIOLATION, message);
        return w.toByteArray();
    }

    public static byte[] hostCallBridgeFailure(String message) {
        WireWriter w = new WireWriter();
        w.writeString(HCC_BRIDGE_FAILURE, message);
        return w.toByteArray();
    }
}
