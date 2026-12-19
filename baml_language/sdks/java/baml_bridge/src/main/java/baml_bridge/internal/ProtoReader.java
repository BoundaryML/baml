package baml_bridge.internal;

import baml_bridge.BamlError;
import baml_bridge.BamlHandle;
import baml_bridge.BamlOpaque;
import baml_bridge.BamlPanic;
import baml_bridge.BamlType;
import baml_bridge.TypeRegistry;
import baml_sdk.baml.media.Audio;
import baml_sdk.baml.media.Image;
import baml_sdk.baml.media.Pdf;
import baml_sdk.baml.media.Video;

import java.lang.reflect.Constructor;
import java.math.BigInteger;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

public final class ProtoReader {
    private static final int RESULT_OK = 1;
    private static final int RESULT_ERROR = 2;
    private static final int RESULT_PANIC = 3;

    private static final int ERR_VALUE = 1;
    private static final int ERR_TRACE = 2;
    private static final int PANIC_VALUE = 1;
    private static final int PANIC_TRACE = 2;
    private static final int PANIC_IS_EXIT = 3;
    private static final int PANIC_EXIT_CODE = 4;

    private static final int OV_NULL = 2;
    private static final int OV_STRING = 3;
    private static final int OV_INT = 4;
    private static final int OV_FLOAT = 5;
    private static final int OV_BOOL = 6;
    private static final int OV_CLASS = 7;
    private static final int OV_ENUM = 8;
    private static final int OV_LITERAL = 9;
    private static final int OV_LIST = 11;
    private static final int OV_MAP = 12;
    private static final int OV_UNION = 13;
    private static final int OV_HANDLE = 16;
    private static final int OV_MEDIA = 17;
    private static final int OV_PROMPT_AST = 18;
    private static final int OV_UINT8ARRAY = 19;
    private static final int OV_BIGINT = 20;
    private static final int OV_TY = 21;
    private static final int OV_TUPLE = 23;

    private static final int LIT_STRING = 1;
    private static final int LIT_INT = 2;
    private static final int LIT_BOOL = 3;
    private static final int LIT_BIGINT = 4;
    private static final int LIT_FLOAT = 5;

    private static final int LIST_ITEM_TYPE = 1;
    private static final int LIST_ITEMS = 2;
    private static final int MAP_KEY_TYPE = 1;
    private static final int MAP_VALUE_TYPE = 2;
    private static final int MAP_ENTRIES = 3;
    private static final int MAP_ENTRY_KEY = 1;
    private static final int MAP_ENTRY_VALUE = 2;
    private static final int TUPLE_ITEMS = 1;
    private static final int TUPLE_TYPE = 2;

    private static final int CLASS_NAME = 1;
    private static final int CLASS_FIELDS = 2;
    private static final int CLASS_TYPE_ARGS = 3;
    private static final int ENUM_NAME = 1;
    private static final int ENUM_VALUE = 2;

    private static final int MEDIA_KIND = 1;
    private static final int MEDIA_MIME_TYPE = 2;
    private static final int MEDIA_URL = 3;
    private static final int MEDIA_BASE64 = 4;
    private static final int MEDIA_FILE_CONTENT = 6;
    private static final int MEDIA_VALUE_IMAGE = 1;
    private static final int MEDIA_VALUE_AUDIO = 2;
    private static final int MEDIA_VALUE_PDF = 3;
    private static final int MEDIA_VALUE_VIDEO = 4;

    private static final int FILE_CONTENT_NAME = 1;
    private static final int FILE_CONTENT_BASE64 = 2;

    private static final int UNION_SELF_TYPE = 4;
    private static final int UNION_VALUE = 6;
    private static final int UNION_SELECTED_OPTION_INDEX = 8;

    private static final int HANDLE_KEY = 1;
    private static final int HANDLE_TYPE = 2;
    private static final int HANDLE_TY = 3;
    private static final int HANDLE_PIN = 4;

    private static final int TO_HOST_ARGS = 1;
    private static final int TO_HOST_ARG_VALUE = 1;
    private static final int TO_HOST_ARG_NAME = 2;
    private static final int TO_HOST_ARG_IS_OPTIONAL = 3;

    private static final String HOST_CALLABLE_CLASS = "baml.errors.HostCallable";

    private static final String PROMPT_CLASS = "ai.Prompt";

    private static final String TYPE_CLASS = "reflect.Type";

    private static final int TY_FUNCTION_PARAMS = 3;
    private static final int TY_FUNCTION_PARAM_NAME = 1;

    private static final int ADT_MEDIA_IMAGE = 6;
    private static final int ADT_MEDIA_AUDIO = 7;
    private static final int ADT_MEDIA_VIDEO = 8;
    private static final int ADT_MEDIA_PDF = 9;
    private static final int ADT_TAGGED_HEAP_HANDLE = 14;
    private static final int ADT_FUNCTION_SPEC = 17;

    private static final int TY_PRIMITIVE = 1;
    private static final int TY_CLASS = 2;
    private static final int TY_ENUM = 3;
    private static final int TY_LIST = 4;
    private static final int TY_MAP = 5;
    private static final int TY_OPTIONAL = 6;
    private static final int TY_UNION = 7;
    private static final int TY_LITERAL = 8;
    private static final int TY_TYPE_ALIAS = 9;
    private static final int TY_UNKNOWN = 10;
    private static final int TY_MEDIA = 11;
    private static final int TY_FUNCTION = 14;
    private static final int TY_TUPLE = 25;

    private static final int TY_NAME = 1;
    private static final int TY_CLASS_TYPE_ARGS = 2;
    private static final int TY_PRIMITIVE_KIND = 1;
    private static final int TY_MEDIA_KIND = 1;
    private static final int TY_LIST_ITEM = 1;
    private static final int TY_MAP_KEY = 1;
    private static final int TY_MAP_VALUE = 2;
    private static final int TY_OPTIONAL_INNER = 1;
    private static final int TY_UNION_OPTIONS = 1;
    private static final int TY_TUPLE_ITEMS = 1;

    private static final int PRIM_STRING = 1;
    private static final int PRIM_INT = 2;
    private static final int PRIM_FLOAT = 3;
    private static final int PRIM_BOOL = 4;
    private static final int PRIM_NULL = 5;
    private static final int PRIM_BYTES = 6;
    private static final int PRIM_BIGINT = 7;

    private static final int MEDIA_IMAGE = 1;
    private static final int MEDIA_AUDIO = 2;
    private static final int MEDIA_VIDEO = 3;
    private static final int MEDIA_PDF = 4;
    private static final int MEDIA_GENERIC = 5;

    private ProtoReader() {}

    public static Object decodeOutboundResult(byte[] data) {
        return decodeOutboundResult(data, null);
    }

    public static Object decodeOutboundResult(byte[] data, BamlType returnDesc) {
        WireReader r = new WireReader(data);
        int arm = 0;
        byte[] okBytes = null;
        byte[] errBytes = null;
        byte[] panicBytes = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case RESULT_OK -> {
                    okBytes = r.readBytes();
                    arm = RESULT_OK;
                }
                case RESULT_ERROR -> {
                    errBytes = r.readBytes();
                    arm = RESULT_ERROR;
                }
                case RESULT_PANIC -> {
                    panicBytes = r.readBytes();
                    arm = RESULT_PANIC;
                }
                default -> r.skipField(wire);
            }
        }
        return switch (arm) {
            case RESULT_ERROR -> throw decodeError(errBytes);
            case RESULT_PANIC -> throw decodePanic(panicBytes);
            case RESULT_OK -> decodeWithDesc(okBytes, returnDesc, false);
            default -> null;
        };
    }

    private static RuntimeException decodeError(byte[] errBytes) {
        WireReader r = new WireReader(errBytes);
        byte[] valueBytes = null;
        List<String> trace = new ArrayList<>();
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case ERR_VALUE -> valueBytes = r.readBytes();
                case ERR_TRACE -> trace.add(r.readString());
                default -> r.skipField(wire);
            }
        }
        String className = valueBytes == null ? null : outboundClassFqn(valueBytes);
        Object value = valueBytes == null ? null : decodeValue(new WireReader(valueBytes), true);
        if (HOST_CALLABLE_CLASS.equals(className)) {
            Throwable original = rehydrateHostThrowable(value);
            if (original != null) {
                throw sneakyThrow(original);
            }
        }
        if (TYPE_MISMATCH_CLASS.equals(className)) {
            return BamlTraceback.splice(
                    new baml_bridge.BamlTypeMismatchError(typeMismatchMessage(value), value, trace, className),
                    trace);
        }
        return BamlTraceback.splice(new BamlError(value, trace, className), trace);
    }

    private static final String TYPE_MISMATCH_CLASS = "baml.errors.TypeMismatch";

    public static final class HostCallArgs {
        public final List<Object> positional;
        public final Map<String, Object> optional;

        HostCallArgs(List<Object> positional, Map<String, Object> optional) {
            this.positional = positional;
            this.optional = optional;
        }
    }

    public static HostCallArgs decodeBamlToHostCall(
            byte[] bytes,
            BamlType[] positionalDescs,
            String[] optionalNames,
            BamlType[] optionalDescs) {
        WireReader r = new WireReader(bytes);
        List<Object> positional = new ArrayList<>();
        Map<String, Object> optional = new LinkedHashMap<>();
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == TO_HOST_ARGS) {
                decodeToHostArg(
                        r.readMessage(),
                        positional,
                        optional,
                        positionalDescs,
                        optionalNames,
                        optionalDescs);
            } else {
                r.skipField(wire);
            }
        }
        return new HostCallArgs(positional, optional);
    }

    private static void decodeToHostArg(
            WireReader r,
            List<Object> positional,
            Map<String, Object> optional,
            BamlType[] positionalDescs,
            String[] optionalNames,
            BamlType[] optionalDescs) {
        byte[] valueBytes = null;
        String argName = "";
        boolean isOptional = false;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case TO_HOST_ARG_VALUE -> valueBytes = r.readBytes();
                case TO_HOST_ARG_NAME -> argName = r.readString();
                case TO_HOST_ARG_IS_OPTIONAL -> isOptional = r.readVarint() != 0;
                default -> r.skipField(wire);
            }
        }
        BamlType desc = isOptional
                ? optionalDescByName(argName, optionalNames, optionalDescs)
                : positional.size() < positionalDescs.length
                        ? positionalDescs[positional.size()]
                        : null;
        Object value = valueBytes == null ? null : decodeWithDesc(valueBytes, desc, false);
        if (isOptional) {
            optional.put(argName, value);
        } else {
            positional.add(value);
        }
    }

    private static BamlType optionalDescByName(
            String argName, String[] optionalNames, BamlType[] optionalDescs) {
        assert optionalNames.length == optionalDescs.length;
        for (int i = 0; i < optionalNames.length; i++) {
            if (optionalNames[i].equals(argName)) {
                return optionalDescs[i];
            }
        }
        return null;
    }

    private static Throwable rehydrateHostThrowable(Object value) {
        BamlHandle handle = hostOpaqueHandle(value);
        if (handle == null || handle.handleType() != BamlHandle.HOST_VALUE_OPAQUE) {
            return null;
        }
        if (!(baml_bridge.HostCalls.lookup(handle.key()) instanceof Throwable original)) {
            return null;
        }
        handle.close();
        return original;
    }

    private static BamlHandle hostOpaqueHandle(Object value) {
        if (value instanceof Map<?, ?> map) {
            return map.get("_handle") instanceof BamlHandle handle ? handle : null;
        }
        if (value == null) {
            return null;
        }
        try {
            Object h = value.getClass().getMethod("_handle").invoke(value);
            return h instanceof BamlHandle handle ? handle : null;
        } catch (ReflectiveOperationException | RuntimeException ignored) {
            return null;
        }
    }

    @SuppressWarnings("unchecked")
    private static <T extends Throwable> RuntimeException sneakyThrow(Throwable t) throws T {
        throw (T) t;
    }

    private static String typeMismatchMessage(Object value) {
        Object message = extractMessageField(value);
        if (message != null) {
            return message.toString();
        }
        return value == null ? "null" : value.toString();
    }

    private static Object extractMessageField(Object value) {
        if (value instanceof Map<?, ?> map) {
            return map.get("message");
        }
        if (value == null) {
            return null;
        }
        try {
            return value.getClass().getMethod("message").invoke(value);
        } catch (ReflectiveOperationException | RuntimeException ignored) {
            return null;
        }
    }

    private static Error decodePanic(byte[] panicBytes) {
        WireReader r = new WireReader(panicBytes);
        byte[] valueBytes = null;
        List<String> trace = new ArrayList<>();
        boolean isExit = false;
        long exitCode = 0;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case PANIC_VALUE -> valueBytes = r.readBytes();
                case PANIC_TRACE -> trace.add(r.readString());
                case PANIC_IS_EXIT -> isExit = r.readVarint() != 0;
                case PANIC_EXIT_CODE -> exitCode = r.readVarint();
                default -> r.skipField(wire);
            }
        }
        if (isExit) {
            Runtime.getRuntime().halt((int) exitCode);
            return new AssertionError("halt returned");
        }
        String className = valueBytes == null ? null : outboundClassFqn(valueBytes);
        Object value = valueBytes == null ? null : decodeValue(new WireReader(valueBytes), true);
        return BamlTraceback.splice(new BamlPanic(value, trace, className), trace);
    }

    public static Object decodeValue(WireReader r, boolean lenient) {
        Object result = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case OV_NULL -> {
                    r.skipField(wire);
                    result = null;
                }
                case OV_STRING -> result = r.readString();
                case OV_INT -> result = r.readVarint();
                case OV_FLOAT -> result = r.readDouble();
                case OV_BOOL -> result = r.readVarint() != 0;
                case OV_LITERAL -> result = decodeLiteral(r.readMessage());
                case OV_LIST -> result = decodeList(r.readMessage(), lenient);
                case OV_MAP -> result = decodeMap(r.readMessage(), lenient);
                case OV_TUPLE -> result = decodeTuple(r.readBytes(), lenient);
                case OV_UNION -> result = decodeUnionVariant(r.readMessage(), lenient);
                case OV_UINT8ARRAY -> result = r.readBytes();
                case OV_BIGINT -> result = parseHexBigInt(r.readString());
                case OV_CLASS -> result = decodeClass(r.readMessage(), lenient);
                case OV_ENUM -> result = decodeEnum(r.readMessage());
                case OV_HANDLE -> result = decodeHandle(r.readMessage());
                case OV_PROMPT_AST -> result = baml_bridge.BamlPrompt.fromWire(r.readBytes());
                case OV_TY -> result = decodeTypeValue(r.readBytes(), lenient);
                case OV_MEDIA -> result = decodeMedia(r.readMessage());
                default -> r.skipField(wire);
            }
        }
        return result;
    }

    private static Object decodeTypeValue(byte[] bamlTy, boolean lenient) {
        try {
            return BamlType.adoptWireTy(bamlTy);
        } catch (IllegalStateException unrepresentable) {
            if (lenient) {
                return null;
            }
            throw new BamlError(unrepresentable.getMessage(), List.of(), null);
        }
    }

    private static Object decodeMedia(WireReader r) {
        int kind = 0;
        String mimeType = null;
        int source = 0;
        String value = null;
        String name = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case MEDIA_KIND -> kind = (int) r.readVarint();
                case MEDIA_MIME_TYPE -> mimeType = r.readString();
                case MEDIA_URL, MEDIA_BASE64 -> {
                    source = field;
                    value = r.readString();
                }
                case MEDIA_FILE_CONTENT -> {
                    source = field;
                    name = "";
                    value = "";
                    WireReader content = r.readMessage();
                    while (content.hasRemaining()) {
                        int contentTag = content.readTag();
                        switch (WireReader.fieldOf(contentTag)) {
                            case FILE_CONTENT_NAME -> name = content.readString();
                            case FILE_CONTENT_BASE64 -> value = content.readString();
                            default -> content.skipField(WireReader.wireOf(contentTag));
                        }
                    }
                }
                default -> r.skipField(wire);
            }
        }
        if (source == 0) {
            throw new BamlError(
                    "BEX emitted a portable media value with no content", List.of(), null);
        }
        return switch (kind) {
            case MEDIA_VALUE_IMAGE -> constructMedia(source, value, name, mimeType,
                    Image::from_url, Image::from_base64, Image::from_file_content);
            case MEDIA_VALUE_AUDIO -> constructMedia(source, value, name, mimeType,
                    Audio::from_url, Audio::from_base64, Audio::from_file_content);
            case MEDIA_VALUE_PDF -> constructMedia(source, value, name, mimeType,
                    Pdf::from_url, Pdf::from_base64, Pdf::from_file_content);
            case MEDIA_VALUE_VIDEO -> constructMedia(source, value, name, mimeType,
                    Video::from_url, Video::from_base64, Video::from_file_content);
            default -> throw new BamlError(
                    "BEX emitted unsupported portable media kind " + kind, List.of(), null);
        };
    }

    @FunctionalInterface
    private interface MediaConstructor {
        Object construct(String value, String mimeType);
    }

    @FunctionalInterface
    private interface NamedMediaConstructor {
        Object construct(String file, String base64, String mimeType);
    }

    private static Object constructMedia(
            int source,
            String value,
            String name,
            String mimeType,
            MediaConstructor fromUrl,
            MediaConstructor fromBase64,
            NamedMediaConstructor fromFileContent) {
        return switch (source) {
            case MEDIA_URL -> fromUrl.construct(value, mimeType);
            case MEDIA_BASE64 -> fromBase64.construct(value, mimeType);
            case MEDIA_FILE_CONTENT -> fromFileContent.construct(name, value, mimeType);
            default -> throw new AssertionError("unknown portable media source " + source);
        };
    }

    private static Object decodeLiteral(WireReader r) {
        Object result = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case LIT_STRING -> result = r.readString();
                case LIT_INT -> result = r.readVarint();
                case LIT_BOOL -> result = r.readVarint() != 0;
                case LIT_BIGINT -> result = parseHexBigInt(r.readString());
                case LIT_FLOAT -> result = Double.parseDouble(r.readString());
                default -> r.skipField(wire);
            }
        }
        return result;
    }

    private static List<Object> decodeList(WireReader r, boolean lenient) {
        List<Object> items = new ArrayList<>();
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == LIST_ITEMS) {
                items.add(decodeValue(r.readMessage(), lenient));
            } else {
                r.skipField(wire);
            }
        }
        return items;
    }

    private static Object decodeTuple(byte[] tupleBytes, boolean lenient) {
        WireTuple tuple = WireTuple.read(tupleBytes);
        BamlType carried = tuple.carriedType();
        if (carried == null || carried.tupleItems().size() != tuple.items.size()) {
            List<Object> items = new ArrayList<>(tuple.items.size());
            for (byte[] item : tuple.items) {
                items.add(decodeValue(new WireReader(item), lenient));
            }
            return java.util.Collections.unmodifiableList(items);
        }
        return tupleRepresentation(carried, tuple.decodeSlots(carried, lenient), carried);
    }

    private static final class WireTuple {
        final List<byte[]> items = new ArrayList<>();
        byte[] tupleType;

        static WireTuple read(byte[] tupleBytes) {
            WireTuple tuple = new WireTuple();
            WireReader r = new WireReader(tupleBytes);
            while (r.hasRemaining()) {
                int tag = r.readTag();
                switch (WireReader.fieldOf(tag)) {
                    case TUPLE_ITEMS -> tuple.items.add(r.readBytes());
                    case TUPLE_TYPE -> tuple.tupleType = r.readBytes();
                    default -> r.skipField(WireReader.wireOf(tag));
                }
            }
            return tuple;
        }

        BamlType carriedType() {
            if (tupleType == null) {
                return null;
            }
            BamlType carried = BamlType.fromWireTy(tupleType);
            return carried != null && carried.kind() == BamlType.Kind.TUPLE ? carried : null;
        }

        List<Object> decodeSlots(BamlType tupleType, boolean lenient) {
            List<BamlType> slots = tupleType.tupleItems();
            List<Object> decoded = new ArrayList<>(items.size());
            try {
                for (int i = 0; i < items.size(); i++) {
                    decoded.add(decodeWithDesc(items.get(i), slots.get(i), lenient));
                }
            } catch (RuntimeException failed) {
                decoded.forEach(ProtoReader::releaseDecoded);
                throw failed;
            }
            return decoded;
        }
    }

    private static void releaseDecoded(Object value) {
        if (value instanceof BamlHandle handle) {
            handle.close();
        } else if (value instanceof baml_bridge.BamlMedia media) {
            media.bamlHandle().close();
        } else if (value instanceof baml_bridge.BamlStream<?> stream) {
            stream.bamlHandle().close();
        } else if (value instanceof Iterable<?> items) {
            items.forEach(ProtoReader::releaseDecoded);
        } else if (value instanceof Map<?, ?> map) {
            map.values().forEach(ProtoReader::releaseDecoded);
        } else if (value instanceof Record record) {
            for (java.lang.reflect.RecordComponent component : record.getClass().getRecordComponents()) {
                try {
                    java.lang.reflect.Method accessor = component.getAccessor();
                    accessor.setAccessible(true);
                    releaseDecoded(accessor.invoke(record));
                } catch (ReflectiveOperationException | RuntimeException ignored) {
                }
            }
        }
    }

    private static Map<String, Object> decodeMap(WireReader r, boolean lenient) {
        Map<String, Object> map = new LinkedHashMap<>();
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == MAP_ENTRIES) {
                decodeMapEntry(r.readMessage(), map, lenient);
            } else {
                r.skipField(wire);
            }
        }
        return map;
    }

    private static void decodeMapEntry(WireReader r, Map<String, Object> into, boolean lenient) {
        String key = null;
        Object value = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case MAP_ENTRY_KEY -> key = r.readString();
                case MAP_ENTRY_VALUE -> value = decodeValue(r.readMessage(), lenient);
                default -> r.skipField(wire);
            }
        }
        into.put(key, value);
    }

    private static Object decodeUnionVariant(WireReader r, boolean lenient) {
        byte[] selfTypeBytes = null;
        byte[] innerValueBytes = null;
        Integer selectedOptionIndex = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case UNION_SELF_TYPE -> selfTypeBytes = r.readBytes();
                case UNION_VALUE -> innerValueBytes = r.readBytes();
                case UNION_SELECTED_OPTION_INDEX -> selectedOptionIndex = (int) r.readVarint();
                default -> r.skipField(wire);
            }
        }
        if (innerValueBytes == null) {
            return null;
        }
        Object inner = decodeValue(new WireReader(innerValueBytes), lenient);
        if (inner == null) {
            return null;
        }
        if (selfTypeBytes != null) {
            List<BamlType> arms = selfTypeArms(new WireReader(selfTypeBytes));
            Object record;
            if (arms != null) {
                if (selectedOptionIndex != null) {
                    BamlType rawSelected = selfTypeOptionAt(selfTypeBytes, selectedOptionIndex);
                    if (rawSelected == null) {
                        if (lenient) {
                            return inner;
                        }
                        throw new BamlError(
                                "union selected option index " + selectedOptionIndex
                                        + " does not name a representable non-null arm",
                                List.of(), null);
                    }
                    BamlType selectedType = hostSelectedType(rawSelected);
                    inner = decodeWithDesc(innerValueBytes, selectedType, lenient);
                    record = TypeRegistry.constructUnionForArmsSelected(arms, selectedType, inner);
                } else {
                    record = TypeRegistry.constructUnionForArms(arms, innerValueBytes, inner);
                }
            } else {
                String fqn = selfTypeFqn(new WireReader(selfTypeBytes));
                record = fqn == null
                        ? null
                        : selectedOptionIndex == null
                                ? TypeRegistry.constructUnionForFqn(fqn, innerValueBytes, inner)
                                : TypeRegistry.constructUnionForFqnAtIndex(
                                        fqn, selectedOptionIndex, inner);
            }
            if (record != null) {
                return record;
            }
        }
        return inner;
    }

    private static List<BamlType> selfTypeArms(WireReader ty) {
        while (ty.hasRemaining()) {
            int tag = ty.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == TY_UNION) {
                List<BamlType> arms = new ArrayList<>();
                WireReader u = ty.readMessage();
                while (u.hasRemaining()) {
                    int t = u.readTag();
                    if (WireReader.fieldOf(t) == TY_UNION_OPTIONS) {
                        BamlType arm = wireArmType(u.readMessage());
                        if (arm != null) {
                            arms.add(arm);
                        }
                    } else {
                        u.skipField(WireReader.wireOf(t));
                    }
                }
                return arms;
            }
            ty.skipField(wire);
        }
        return null;
    }

    private static String selfTypeFqn(WireReader ty) {
        while (ty.hasRemaining()) {
            int tag = ty.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == TY_CLASS || field == TY_ENUM || field == TY_TYPE_ALIAS) {
                return nameField(ty.readMessage());
            }
            ty.skipField(wire);
        }
        return null;
    }

    private static BamlType wireArmType(WireReader ty) {
        if (ty == null) {
            return null;
        }
        BamlType result = null;
        while (ty.hasRemaining()) {
            int tag = ty.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case TY_PRIMITIVE -> result = wirePrimitiveType(ty.readMessage());
                case TY_CLASS, TY_ENUM, TY_TYPE_ALIAS -> result = BamlType.classByFqn(nameField(ty.readMessage()));
                case TY_LIST -> {
                    BamlType item = wireArmType(subTy(ty.readMessage(), TY_LIST_ITEM));
                    result = item == null ? null : BamlType.list(item);
                }
                case TY_MAP -> result = wireMapType(ty.readMessage());
                case TY_TUPLE -> result = wireTupleType(ty.readMessage());
                case TY_OPTIONAL -> result = wireArmType(subTy(ty.readMessage(), TY_OPTIONAL_INNER));
                case TY_LITERAL -> result = wireLiteralType(ty.readMessage());
                default -> ty.skipField(wire);
            }
        }
        return result;
    }

    private static BamlType wirePrimitiveType(WireReader msg) {
        long kind = 0;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            if (WireReader.fieldOf(tag) == TY_PRIMITIVE_KIND) {
                kind = msg.readVarint();
            } else {
                msg.skipField(WireReader.wireOf(tag));
            }
        }
        return switch ((int) kind) {
            case PRIM_STRING -> BamlType.STRING;
            case PRIM_INT -> BamlType.INT;
            case PRIM_FLOAT -> BamlType.FLOAT;
            case PRIM_BOOL -> BamlType.BOOL;
            case PRIM_BIGINT -> BamlType.BIGINT;
            default -> null;
        };
    }

    private static BamlType wireMapType(WireReader map) {
        BamlType key = null;
        BamlType value = null;
        while (map.hasRemaining()) {
            int tag = map.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == TY_MAP_KEY) {
                key = wireArmType(map.readMessage());
            } else if (field == TY_MAP_VALUE) {
                value = wireArmType(map.readMessage());
            } else {
                map.skipField(wire);
            }
        }
        return (key == null || value == null) ? null : BamlType.map(key, value);
    }

    private static BamlType wireTupleType(WireReader tuple) {
        List<BamlType> items = new ArrayList<>();
        while (tuple.hasRemaining()) {
            int tag = tuple.readTag();
            if (WireReader.fieldOf(tag) == TY_TUPLE_ITEMS) {
                BamlType item = wireArmType(tuple.readMessage());
                if (item == null) {
                    return null;
                }
                items.add(item);
            } else {
                tuple.skipField(WireReader.wireOf(tag));
            }
        }
        return items.isEmpty() ? null : BamlType.tuple(items.toArray(new BamlType[0]));
    }

    private static BamlType wireLiteralType(WireReader msg) {
        BamlType result = null;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case LIT_STRING -> result = BamlType.literalString(msg.readString());
                case LIT_INT -> result = BamlType.literalInt(msg.readVarint());
                case LIT_BOOL -> result = BamlType.literalBool(msg.readVarint() != 0);
                case LIT_BIGINT -> result = BamlType.literalBigint(new BigInteger(msg.readString()));
                case LIT_FLOAT -> result = BamlType.literalFloat(msg.readString());
                default -> msg.skipField(wire);
            }
        }
        return result;
    }

    private static String nameField(WireReader msg) {
        String name = null;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            if (WireReader.fieldOf(tag) == TY_NAME) {
                name = msg.readString();
            } else {
                msg.skipField(WireReader.wireOf(tag));
            }
        }
        return name == null ? "?" : name;
    }

    private static WireReader subTy(WireReader msg, int wantField) {
        WireReader found = null;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == wantField && found == null) {
                found = msg.readMessage();
            } else {
                msg.skipField(wire);
            }
        }
        return found;
    }

    private static Object decodeClass(WireReader r, boolean lenient) {
        String fqn = null;
        Map<String, Object> fields = new LinkedHashMap<>();
        List<byte[]> typeArgBytes = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case CLASS_NAME -> fqn = r.readString();
                case CLASS_FIELDS -> decodeMapEntry(r.readMessage(), fields, lenient);
                case CLASS_TYPE_ARGS -> {
                    if (typeArgBytes == null) {
                        typeArgBytes = new ArrayList<>();
                    }
                    typeArgBytes.add(r.readBytes());
                }
                default -> r.skipField(wire);
            }
        }
        Object instance = TypeRegistry.constructClass(fqn, fields);
        if (instance == null) {
            return fields;
        }
        bindReifiedTypeArgs(instance, typeArgBytes);
        return instance;
    }

    private static void bindReifiedTypeArgs(Object instance, List<byte[]> typeArgBytes) {
        if (typeArgBytes == null || typeArgBytes.isEmpty()) {
            return;
        }
        List<BamlType> tokens = new ArrayList<>(typeArgBytes.size());
        for (byte[] tyBytes : typeArgBytes) {
            BamlType token = BamlType.fromWireTy(tyBytes);
            if (token == null) {
                return;
            }
            tokens.add(token);
        }
        TypeRegistry.bindTypeArgs(instance, tokens);
    }

    private static Object decodeEnum(WireReader r) {
        String fqn = null;
        String variant = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case ENUM_NAME -> fqn = r.readString();
                case ENUM_VALUE -> variant = r.readString();
                default -> r.skipField(wire);
            }
        }
        Object constant = TypeRegistry.resolveEnum(fqn, variant);
        return constant != null ? constant : variant;
    }

    private static Object decodeHandle(WireReader r) {
        HandleWire wire = readHandleWire(r);
        int handleType = wire.type();
        byte[] tyBytes = wire.ty();
        String classFqn = wire.classFqn();
        BamlHandle handle = wire.take(classFqn);
        if (handleType == BamlHandle.ADT_RUNTIME_VALUE
                && classFqn != null
                && TypeRegistry.isOpaqueClass(classFqn)) {
            BamlOpaque instance = TypeRegistry.constructOpaque(classFqn, handle);
            bindReifiedTypeArgs(instance, classTypeArgs(tyBytes));
            return instance;
        }
        return switch (handleType) {
            case ADT_MEDIA_IMAGE -> Image.fromHandle(handle);
            case ADT_MEDIA_AUDIO -> Audio.fromHandle(handle);
            case ADT_MEDIA_VIDEO -> Video.fromHandle(handle);
            case ADT_MEDIA_PDF -> Pdf.fromHandle(handle);
            case ADT_TAGGED_HEAP_HANDLE -> baml_bridge.BamlStream.fromHandle(handle, streamValueType(tyBytes));
            case ADT_FUNCTION_SPEC -> baml_bridge.BamlFunctionSpec.fromHandle(handle);
            default -> handle;
        };
    }

    private static BamlType streamValueType(byte[] handleTy) {
        BamlType stream = handleTy == null ? null : BamlType.fromWireTy(handleTy);
        return stream != null
                        && stream.kind() == BamlType.Kind.CLASS
                        && stream.classTypeArgs().size() == 1
                ? stream.classTypeArgs().get(0)
                : null;
    }

    public static Object decodeWithDesc(byte[] valueBytes, BamlType desc, boolean lenient) {
        if (valueBytes == null) {
            return null;
        }
        if (desc == null) {
            return decodeValue(new WireReader(valueBytes), lenient);
        }
        switch (desc.kind()) {
            case LIST:
                return decodeListWithDesc(valueBytes, desc.listItem(), lenient);
            case MAP:
                return decodeMapWithDesc(valueBytes, desc.mapValue(), lenient);
            case TUPLE:
                return decodeTupleWithDesc(valueBytes, desc, lenient);
            case CLASS:
            case ENUM:
            case TYPE_ALIAS:
                if (desc.fqn() == null) {
                    return decodeValue(new WireReader(valueBytes), lenient);
                }
                return decodeFqnWithDesc(valueBytes, desc.fqn(), lenient);
            case UNION:
                if (literalBaseOf(desc) != null || mentionsTypeVar(desc) || mentionsRuntimeDeclaration(desc)) {
                    return decodeValue(new WireReader(valueBytes), lenient);
                }
                return decodeUnionWithDesc(valueBytes, desc, lenient);
            case OPTIONAL:
                return decodeWithDesc(valueBytes, desc.optionalInner(), lenient);
            case FUNCTION:
                return decodeCallable(valueBytes, desc, lenient);
            case PRIMITIVE:
            case LITERAL:
            case ENUM_VARIANT:
            case MEDIA:
            case INTERFACE:
            case NEVER:
            case TYPEVAR:
            case UNKNOWN:
            case OPAQUE:
            default:
                return decodeValue(new WireReader(valueBytes), lenient);
        }
    }

    private static Object decodeListWithDesc(byte[] valueBytes, BamlType elemDesc, boolean lenient) {
        byte[] listBytes = outboundSub(valueBytes, OV_LIST);
        if (listBytes == null) {
            return decodeValue(new WireReader(valueBytes), lenient);
        }
        WireReader r = new WireReader(listBytes);
        List<Object> items = new ArrayList<>();
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == LIST_ITEMS) {
                items.add(decodeWithDesc(r.readBytes(), elemDesc, lenient));
            } else {
                r.skipField(wire);
            }
        }
        return items;
    }

    private static Object decodeTupleWithDesc(byte[] valueBytes, BamlType tupleDesc, boolean lenient) {
        byte[] tupleBytes = outboundSub(valueBytes, OV_TUPLE);
        if (tupleBytes == null) {
            return decodeValue(new WireReader(valueBytes), lenient);
        }
        WireTuple tuple = WireTuple.read(tupleBytes);
        List<BamlType> slots = tupleDesc.tupleItems();
        if (tuple.items.size() != slots.size()) {
            if (lenient) {
                return decodeValue(new WireReader(valueBytes), true);
            }
            throw new BamlError(
                    "a " + tupleDesc + " has " + slots.size() + " slots, but the engine sent a tuple of "
                            + tuple.items.size(),
                    List.of(),
                    null);
        }
        BamlType carried = tuple.carriedType();
        BamlType identity = carried != null && carried.tupleItems().size() == slots.size()
                        && mentionsTypeVar(tupleDesc)
                ? carried
                : tupleDesc;
        return tupleRepresentation(identity, tuple.decodeSlots(identity, lenient), carried);
    }

    static Object tupleRepresentation(BamlType tupleType, List<Object> items, BamlType carried) {
        Object record;
        try {
            record = TypeRegistry.constructTuple(tupleType, items);
        } catch (RuntimeException refused) {
            items.forEach(ProtoReader::releaseDecoded);
            throw refused;
        }
        if (record != null) {
            return record;
        }
        List<Object> unionList = unionListFallback(tupleType, items);
        return baml_bridge.BamlTupleList.of(
                carried != null && carried.tupleItems().size() == items.size() ? carried : tupleType,
                unionList != null ? unionList : items,
                items);
    }

    private static List<Object> unionListFallback(BamlType tupleType, List<Object> items) {
        List<BamlType> join = new ArrayList<>();
        List<List<Integer>> slotMembers = new ArrayList<>();
        for (BamlType slot : tupleType.tupleItems()) {
            List<Integer> members = new ArrayList<>();
            for (BamlType member : nonNullMembers(slot)) {
                if (member.isWildcard() || mentionsTypeVar(member)) {
                    return null;
                }
                int index = join.indexOf(member);
                if (index < 0) {
                    index = join.size();
                    join.add(member);
                }
                members.add(index);
            }
            slotMembers.add(members);
        }
        int k = join.size();
        if (k <= 1 || literalBaseOf(BamlType.union(join.toArray(new BamlType[0]))) != null) {
            return new ArrayList<>(items);
        }
        if (k > 10) {
            return null;
        }
        List<Object> wrapped = new ArrayList<>(items.size());
        for (int i = 0; i < items.size(); i++) {
            Object item = items.get(i);
            if (item == null) {
                wrapped.add(null);
                continue;
            }
            List<Integer> members = slotMembers.get(i);
            int member = 0;
            Object inner = item;
            if (members.size() > 1) {
                if (!(item instanceof baml_bridge.BamlUnion)) {
                    return null;
                }
                member = unionArmIndex(item);
                if (member < 0 || member >= members.size()) {
                    return null;
                }
                inner = unionArmValue(item);
            } else if (members.isEmpty()) {
                return null;
            }
            wrapped.add(wrapArm(k, members.get(member), inner));
        }
        return wrapped;
    }

    private static List<BamlType> nonNullMembers(BamlType type) {
        return switch (type.kind()) {
            case OPTIONAL -> nonNullMembers(type.optionalInner());
            case UNION -> type.unionOptions().stream()
                    .flatMap(option -> nonNullMembers(option).stream())
                    .toList();
            default -> type.equals(BamlType.NULL) ? List.of() : List.of(type);
        };
    }

    private static int unionArmIndex(Object arm) {
        String simpleName = arm.getClass().getSimpleName();
        if (!simpleName.startsWith("Arm")) {
            return -1;
        }
        try {
            return Integer.parseInt(simpleName.substring(3));
        } catch (NumberFormatException e) {
            return -1;
        }
    }

    private static Object unionArmValue(Object arm) {
        try {
            return arm.getClass().getMethod("value").invoke(arm);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(
                    "BamlUnion arm record without a value() accessor: " + arm.getClass(), e);
        }
    }

    private static Object decodeMapWithDesc(byte[] valueBytes, BamlType valueDesc, boolean lenient) {
        byte[] mapBytes = outboundSub(valueBytes, OV_MAP);
        if (mapBytes == null) {
            return decodeValue(new WireReader(valueBytes), lenient);
        }
        WireReader r = new WireReader(mapBytes);
        Map<String, Object> map = new LinkedHashMap<>();
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == MAP_ENTRIES) {
                WireReader e = r.readMessage();
                String key = null;
                byte[] vb = null;
                while (e.hasRemaining()) {
                    int t = e.readTag();
                    int ef = WireReader.fieldOf(t);
                    int ew = WireReader.wireOf(t);
                    switch (ef) {
                        case MAP_ENTRY_KEY -> key = e.readString();
                        case MAP_ENTRY_VALUE -> vb = e.readBytes();
                        default -> e.skipField(ew);
                    }
                }
                map.put(key, vb == null ? null : decodeWithDesc(vb, valueDesc, lenient));
            } else {
                r.skipField(wire);
            }
        }
        return map;
    }

    private static Object decodeFqnWithDesc(byte[] valueBytes, String fqn, boolean lenient) {
        if (TypeRegistry.isOpaqueClass(fqn)) {
            return decodeOpaque(valueBytes, fqn, lenient);
        }
        if (TypeRegistry.isClass(fqn)) {
            byte[] classBytes = outboundSub(valueBytes, OV_CLASS);
            if (classBytes == null) {
                return decodeValue(new WireReader(valueBytes), lenient);
            }
            return decodeClassWithDesc(new WireReader(classBytes), lenient);
        }
        if (TypeRegistry.isUnionKey(fqn)) {
            byte[] effective = valueBytes;
            if (outboundArm(valueBytes) == OV_UNION) {
                byte[] inner = extractUnionInner(valueBytes);
                if (inner == null) {
                    return null;
                }
                effective = inner;
            }
            BamlType armType = TypeRegistry.unionArmTokenForFqn(fqn, effective);
            Object inner = armType != null
                    ? decodeWithDesc(effective, armType, lenient)
                    : decodeValue(new WireReader(effective), lenient);
            if (inner == null) {
                return null;
            }
            Object record = TypeRegistry.constructUnionForFqn(fqn, effective, inner);
            return record != null ? record : inner;
        }
        return decodeValue(new WireReader(valueBytes), lenient);
    }

    private static Object decodeOpaque(byte[] valueBytes, String fqn, boolean lenient) {
        Object decoded = decodeValue(new WireReader(valueBytes), lenient);
        if (decoded == null) {
            return null;
        }
        if (decoded instanceof BamlOpaque instance && fqn.equals(instance.bamlHandle().classFqn())) {
            return instance;
        }
        if (lenient) {
            return decoded;
        }
        throw new BamlError(
                "expected a " + fqn + " instance as a runtime-value handle, received "
                        + (decoded instanceof BamlHandle handle
                                ? "a handle of type " + handle.handleType() + " to " + handle.classFqn()
                                : "a " + decoded.getClass().getName()),
                List.of(),
                null);
    }

    private static List<byte[]> classTypeArgs(byte[] tyBytes) {
        WireReader classTy = subTy(new WireReader(tyBytes), TY_CLASS);
        if (classTy == null) {
            return List.of();
        }
        List<byte[]> typeArgs = new ArrayList<>();
        while (classTy.hasRemaining()) {
            int tag = classTy.readTag();
            if (WireReader.fieldOf(tag) == TY_CLASS_TYPE_ARGS) {
                typeArgs.add(classTy.readBytes());
            } else {
                classTy.skipField(WireReader.wireOf(tag));
            }
        }
        return typeArgs;
    }

    private static Object decodeClassWithDesc(WireReader r, boolean lenient) {
        String fqn = null;
        List<String> keys = new ArrayList<>();
        List<byte[]> vals = new ArrayList<>();
        List<byte[]> typeArgBytes = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case CLASS_NAME -> fqn = r.readString();
                case CLASS_FIELDS -> {
                    WireReader e = r.readMessage();
                    String key = null;
                    byte[] vb = null;
                    while (e.hasRemaining()) {
                        int t = e.readTag();
                        int ef = WireReader.fieldOf(t);
                        int ew = WireReader.wireOf(t);
                        switch (ef) {
                            case MAP_ENTRY_KEY -> key = e.readString();
                            case MAP_ENTRY_VALUE -> vb = e.readBytes();
                            default -> e.skipField(ew);
                        }
                    }
                    keys.add(key);
                    vals.add(vb);
                }
                case CLASS_TYPE_ARGS -> {
                    if (typeArgBytes == null) {
                        typeArgBytes = new ArrayList<>();
                    }
                    typeArgBytes.add(r.readBytes());
                }
                default -> r.skipField(wire);
            }
        }
        String[] order = TypeRegistry.classFieldOrder(fqn);
        BamlType[] descs = TypeRegistry.classFieldDescs(fqn);
        Map<String, Object> fields = new LinkedHashMap<>();
        for (int i = 0; i < keys.size(); i++) {
            BamlType fieldDesc = null;
            if (order != null && descs != null) {
                int idx = indexOf(order, keys.get(i));
                if (idx >= 0 && idx < descs.length) {
                    fieldDesc = descs[idx];
                }
            }
            byte[] vb = vals.get(i);
            fields.put(keys.get(i), vb == null ? null : decodeWithDesc(vb, fieldDesc, lenient));
        }
        Object instance = TypeRegistry.constructClass(fqn, fields);
        if (instance == null) {
            return fields;
        }
        bindReifiedTypeArgs(instance, typeArgBytes);
        return instance;
    }

    private static Object decodeUnionWithDesc(byte[] valueBytes, BamlType unionDesc, boolean lenient) {
        byte[] effective = valueBytes;
        BamlType selectedType = null;
        if (outboundArm(valueBytes) == OV_UNION) {
            selectedType = extractUnionSelectedType(valueBytes);
            byte[] inner = extractUnionInner(valueBytes);
            if (inner == null) {
                return null;
            }
            effective = inner;
        }
        int effArm = outboundArm(effective);
        if (effArm == 0 || effArm == OV_NULL) {
            return null;
        }
        List<BamlType> arms = unionDesc.unionOptions();
        int k = arms.size();
        if (selectedType != null) {
            int selectedArm = arms.indexOf(selectedType);
            if (selectedArm >= 0) {
                Object inner = decodeWithDesc(effective, arms.get(selectedArm), lenient);
                return wrapArm(k, selectedArm, inner);
            }
        }
        for (int i = 0; i < k; i++) {
            if (armMatchesValue(arms.get(i), effective)) {
                Object inner = decodeWithDesc(effective, arms.get(i), lenient);
                return wrapArm(k, i, inner);
            }
        }
        throw new BamlError(
                "type-directed union decode: no declared arm matched the wire value"
                        + " for descriptor " + unionDesc,
                List.of(),
                null);
    }

    private static String literalBaseOf(BamlType union) {
        String base = null;
        for (BamlType arm : union.unionOptions()) {
            if (arm.kind() != BamlType.Kind.LITERAL) {
                return null;
            }
            if (base == null) {
                base = arm.literalBase();
            } else if (!base.equals(arm.literalBase())) {
                return null;
            }
        }
        return base;
    }

    private static boolean mentionsRuntimeDeclaration(BamlType type) {
        return switch (type.kind()) {
            case CLASS, ENUM, TYPE_ALIAS, INTERFACE -> type.fqn() == null
                    || (type.kind() == BamlType.Kind.CLASS
                            && type.classTypeArgs().stream().anyMatch(ProtoReader::mentionsRuntimeDeclaration));
            case LIST -> mentionsRuntimeDeclaration(type.listItem());
            case MAP -> mentionsRuntimeDeclaration(type.mapValue());
            case OPTIONAL -> mentionsRuntimeDeclaration(type.optionalInner());
            case UNION -> type.unionOptions().stream().anyMatch(ProtoReader::mentionsRuntimeDeclaration);
            case TUPLE -> type.tupleItems().stream().anyMatch(ProtoReader::mentionsRuntimeDeclaration);
            default -> false;
        };
    }

    private static boolean mentionsTypeVar(BamlType type) {
        if (type.kind() == BamlType.Kind.TYPEVAR) {
            return true;
        }
        switch (type.kind()) {
            case LIST -> {
                return mentionsTypeVar(type.listItem());
            }
            case MAP -> {
                return mentionsTypeVar(type.mapKey()) || mentionsTypeVar(type.mapValue());
            }
            case OPTIONAL -> {
                return mentionsTypeVar(type.optionalInner());
            }
            case UNION -> {
                return type.unionOptions().stream().anyMatch(ProtoReader::mentionsTypeVar);
            }
            case TUPLE -> {
                return type.tupleItems().stream().anyMatch(ProtoReader::mentionsTypeVar);
            }
            case FUNCTION -> {
                return type.functionParams().stream().anyMatch(p -> mentionsTypeVar(p.type()))
                        || mentionsTypeVar(type.functionReturn())
                        || mentionsTypeVar(type.functionThrows());
            }
            default -> {
                return false;
            }
        }
    }

    public static boolean armMatchesValue(BamlType arm, byte[] valueBytes) {
        if (arm.isWildcard()) {
            return true;
        }
        if (arm.kind() == BamlType.Kind.UNION) {
            for (BamlType opt : arm.unionOptions()) {
                if (armMatchesValue(opt, valueBytes)) {
                    return true;
                }
            }
            return false;
        }
        int ov = outboundArm(valueBytes);
        return switch (arm.kind()) {
            case PRIMITIVE -> (arm.isInt() && ov == OV_INT)
                    || (arm.isBigint() && ov == OV_BIGINT)
                    || (arm.isString() && ov == OV_STRING)
                    || (arm.isBool() && ov == OV_BOOL)
                    || (arm.isFloat() && ov == OV_FLOAT)
                    || (arm.equals(BamlType.BYTES) && ov == OV_UINT8ARRAY);
            case MEDIA -> mediaArmMatches(arm, ov, valueBytes);
            case FUNCTION -> {
                HandleWire handle = ov == OV_HANDLE ? handleWire(valueBytes) : null;
                yield handle != null && handle.isCallable();
            }
            case CLASS, ENUM -> namedArmMatches(arm, ov, valueBytes);
            case LITERAL -> literalArmMatches(arm, ov, valueBytes);
            case TYPE -> ov == OV_TY;
            case PROMPT_AST -> ov == OV_PROMPT_AST;
            case LIST -> ov == OV_LIST && containerItemMatches(arm.listItem(), valueBytes, OV_LIST, LIST_ITEM_TYPE);
            case MAP -> ov == OV_MAP && mapArmMatches(arm, valueBytes);
            case TUPLE -> ov == OV_TUPLE && tupleArmMatches(arm, valueBytes);
            case OPTIONAL -> ov == OV_NULL || armMatchesValue(arm.optionalInner(), valueBytes);
            default -> false;
        };
    }

    private static boolean namedArmMatches(BamlType arm, int ov, byte[] valueBytes) {
        if (ov == OV_CLASS || ov == OV_ENUM) {
            String name = namedValueFqn(valueBytes);
            if (arm.fqn().equals(name)) {
                return true;
            }
        }
        if (ov == OV_HANDLE) {
            HandleWire handle = handleWire(valueBytes);
            if (handle != null && arm.fqn().equals(handle.classFqn())) {
                return true;
            }
        }
        if ((ov == OV_PROMPT_AST && PROMPT_CLASS.equals(arm.fqn()))
                || (ov == OV_TY && TYPE_CLASS.equals(arm.fqn()))) {
            return true;
        }
        return TypeRegistry.isUnionKey(arm.fqn())
                && TypeRegistry.unionArmTokenForFqn(arm.fqn(), valueBytes) != null;
    }

    private static boolean mediaArmMatches(BamlType arm, int ov, byte[] valueBytes) {
        int kind = mediaTypeKindOf(ov, valueBytes);
        return kind != 0
                && (arm.equals(BamlType.media(MEDIA_GENERIC)) || arm.equals(BamlType.media(kind)));
    }

    private static int mediaTypeKindOf(int ov, byte[] valueBytes) {
        if (ov == OV_MEDIA) {
            WireReader r = new WireReader(outboundSub(valueBytes, OV_MEDIA));
            int kind = 0;
            while (r.hasRemaining()) {
                int tag = r.readTag();
                if (WireReader.fieldOf(tag) == MEDIA_KIND) {
                    kind = (int) r.readVarint();
                } else {
                    r.skipField(WireReader.wireOf(tag));
                }
            }
            return switch (kind) {
                case MEDIA_VALUE_IMAGE -> MEDIA_IMAGE;
                case MEDIA_VALUE_AUDIO -> MEDIA_AUDIO;
                case MEDIA_VALUE_PDF -> MEDIA_PDF;
                case MEDIA_VALUE_VIDEO -> MEDIA_VIDEO;
                default -> 0;
            };
        }
        if (ov == OV_HANDLE) {
            HandleWire handle = handleWire(valueBytes);
            return handle == null ? 0 : switch (handle.type()) {
                case ADT_MEDIA_IMAGE -> MEDIA_IMAGE;
                case ADT_MEDIA_AUDIO -> MEDIA_AUDIO;
                case ADT_MEDIA_VIDEO -> MEDIA_VIDEO;
                case ADT_MEDIA_PDF -> MEDIA_PDF;
                default -> 0;
            };
        }
        return 0;
    }

    private record HandleWire(long key, int type, byte[] ty, long pin) {
        boolean isCallable() {
            return type == BamlHandle.FUNCTION_REF || type == BamlHandle.HOST_VALUE_CALLABLE;
        }

        boolean isHostValue() {
            return type == BamlHandle.HOST_VALUE_CALLABLE || type == BamlHandle.HOST_VALUE_OPAQUE;
        }

        String classFqn() {
            return ty == null ? null : selfTypeFqn(new WireReader(ty));
        }

        BamlHandle take(String classFqn) {
            if (isHostValue()) {
                return BamlHandle.hostValue(key, type, classFqn, pin);
            }
            assert pin == 0 : "only a host value carries a pin";
            return new BamlHandle(key, type, classFqn);
        }
    }

    private static HandleWire handleWire(byte[] valueBytes) {
        byte[] sub = outboundSub(valueBytes, OV_HANDLE);
        return sub == null ? null : readHandleWire(new WireReader(sub));
    }

    private static HandleWire readHandleWire(WireReader r) {
        long key = 0;
        int type = 0;
        byte[] ty = null;
        long pin = 0;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            switch (WireReader.fieldOf(tag)) {
                case HANDLE_KEY -> key = r.readVarint();
                case HANDLE_TYPE -> type = (int) r.readVarint();
                case HANDLE_TY -> ty = r.readBytes();
                case HANDLE_PIN -> pin = r.readVarint();
                default -> r.skipField(WireReader.wireOf(tag));
            }
        }
        return new HandleWire(key, type, ty, pin);
    }

    private static Object decodeCallable(byte[] valueBytes, BamlType functionType, boolean lenient) {
        Class<?> host = functionType.functionHostInterface();
        if (host == null) {
            return decodeValue(new WireReader(valueBytes), lenient);
        }
        int ov = outboundArm(valueBytes);
        if (ov == 0 || ov == OV_NULL) {
            return null;
        }
        HandleWire handle = ov == OV_HANDLE ? handleWire(valueBytes) : null;
        if (handle != null && handle.type() == BamlHandle.FUNCTION_REF) {
            BamlHandle owned = new BamlHandle(handle.key(), handle.type());
            try {
                if (functionType.functionParams().stream().anyMatch(BamlType.Param::optional)) {
                    throw new BamlError(
                            "a BAML closure of type " + functionType + " has optional parameters, which "
                                    + host.getName() + " cannot pass yet",
                            List.of(),
                            null);
                }
                String[] names = callableParamNames(handle.ty());
                if (names.length != functionType.functionParams().size()) {
                    throw new BamlError(
                            "a BAML closure taking " + names.length + " arguments arrived where "
                                    + functionType + " was declared",
                            List.of(),
                            null);
                }
                return baml_bridge.BamlFfi.bamlClosure(host, owned, names, functionType.functionReturn());
            } catch (RuntimeException refused) {
                owned.close();
                throw refused;
            }
        }
        if (handle != null && handle.type() == BamlHandle.HOST_VALUE_CALLABLE) {
            BamlHandle received = handle.take(handle.classFqn());
            if (baml_bridge.HostCalls.lookup(handle.key()) instanceof baml_bridge.BamlTypedCallable typed
                    && host.isInstance(typed.callable())) {
                received.close();
                return typed.callable();
            }
            if (lenient) {
                return received;
            }
            received.close();
        } else if (lenient) {
            return decodeValue(new WireReader(valueBytes), lenient);
        }
        throw new BamlError(
                "expected a callable " + host.getName() + " for " + functionType + ", received "
                        + (handle == null
                                ? "wire value " + ov
                                : "a handle of type " + handle.type()),
                List.of(),
                null);
    }

    private static String[] callableParamNames(byte[] ty) {
        if (ty == null) {
            throw new BamlError("a BAML closure arrived without its type", List.of(), null);
        }
        byte[] function = outboundSub(ty, TY_FUNCTION);
        if (function == null) {
            throw new BamlError("a BAML closure's type is not a function type", List.of(), null);
        }
        List<String> names = new ArrayList<>();
        WireReader r = new WireReader(function);
        while (r.hasRemaining()) {
            int tag = r.readTag();
            if (WireReader.fieldOf(tag) != TY_FUNCTION_PARAMS) {
                r.skipField(WireReader.wireOf(tag));
                continue;
            }
            String name = null;
            WireReader param = r.readMessage();
            while (param.hasRemaining()) {
                int paramTag = param.readTag();
                if (WireReader.fieldOf(paramTag) == TY_FUNCTION_PARAM_NAME) {
                    name = param.readString();
                } else {
                    param.skipField(WireReader.wireOf(paramTag));
                }
            }
            names.add(name != null ? name : "arg" + names.size());
        }
        return names.toArray(String[]::new);
    }

    private static String namedValueFqn(byte[] valueBytes) {
        byte[] sub = outboundSub(valueBytes, OV_CLASS);
        if (sub == null) {
            sub = outboundSub(valueBytes, OV_ENUM);
        }
        return sub == null ? null : classNameOf(new WireReader(sub));
    }

    private static boolean literalArmMatches(BamlType arm, int ov, byte[] valueBytes) {
        String base = arm.literalBase();
        if (ov == OV_LITERAL) {
            return base.equals(literalValueBase(valueBytes));
        }
        return switch (base) {
            case "string" -> ov == OV_STRING;
            case "int" -> ov == OV_INT;
            case "bool" -> ov == OV_BOOL;
            case "float" -> ov == OV_FLOAT;
            case "bigint" -> ov == OV_BIGINT;
            default -> false;
        };
    }

    private static String literalValueBase(byte[] valueBytes) {
        byte[] lit = outboundSub(valueBytes, OV_LITERAL);
        if (lit == null) {
            return "?";
        }
        WireReader r = new WireReader(lit);
        String base = "?";
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case LIT_STRING -> { r.skipField(wire); base = "string"; }
                case LIT_INT -> { r.skipField(wire); base = "int"; }
                case LIT_BOOL -> { r.skipField(wire); base = "bool"; }
                case LIT_BIGINT -> { r.skipField(wire); base = "bigint"; }
                case LIT_FLOAT -> { r.skipField(wire); base = "float"; }
                default -> r.skipField(wire);
            }
        }
        return base;
    }

    private static boolean containerItemMatches(
            BamlType armInner, byte[] valueBytes, int ovField, int typeField) {
        byte[] container = outboundSub(valueBytes, ovField);
        if (container == null) {
            return false;
        }
        byte[] itemTy = outboundSub(container, typeField);
        if (itemTy == null) {
            return true;
        }
        BamlType wireItem = BamlType.fromWireTy(itemTy);
        return wireItem == null || armInner.matchesStructural(wireItem);
    }

    private static boolean mapArmMatches(BamlType arm, byte[] valueBytes) {
        byte[] mapBytes = outboundSub(valueBytes, OV_MAP);
        if (mapBytes == null) {
            return false;
        }
        byte[] keyTy = outboundSub(mapBytes, MAP_KEY_TYPE);
        byte[] valTy = outboundSub(mapBytes, MAP_VALUE_TYPE);
        if (keyTy == null || valTy == null) {
            return true;
        }
        BamlType wireKey = BamlType.fromWireTy(keyTy);
        BamlType wireVal = BamlType.fromWireTy(valTy);
        if (wireKey == null || wireVal == null) {
            return true;
        }
        return arm.mapKey().matchesStructural(wireKey) && arm.mapValue().matchesStructural(wireVal);
    }

    private static boolean tupleArmMatches(BamlType arm, byte[] valueBytes) {
        byte[] tupleBytes = outboundSub(valueBytes, OV_TUPLE);
        if (tupleBytes == null) {
            return false;
        }
        List<BamlType> slots = arm.tupleItems();
        WireReader r = new WireReader(tupleBytes);
        int i = 0;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field != TUPLE_ITEMS) {
                r.skipField(wire);
                continue;
            }
            byte[] item = r.readBytes();
            if (i >= slots.size()) {
                return false;
            }
            byte[] effective = outboundArm(item) == OV_UNION ? extractUnionInner(item) : item;
            BamlType slot = slots.get(i++);
            if (effective == null || outboundArm(effective) == OV_NULL || outboundArm(effective) == 0) {
                if (!admitsNull(slot)) {
                    return false;
                }
            } else if (!armMatchesValue(slot, effective)) {
                return false;
            }
        }
        return i == slots.size();
    }

    private static boolean admitsNull(BamlType type) {
        return type.isWildcard()
                || type.equals(BamlType.NULL)
                || type.kind() == BamlType.Kind.OPTIONAL
                || (type.kind() == BamlType.Kind.UNION
                        && type.unionOptions().stream().anyMatch(ProtoReader::admitsNull));
    }

    private static Object wrapArm(int k, int idx, Object inner) {
        String className = "baml_bridge.Union" + k + "$Arm" + idx;
        Class<?> cls;
        try {
            cls = Class.forName(className);
        } catch (ClassNotFoundException e) {
            throw new IllegalStateException(
                    "generic union arm class not found on the classpath: " + className, e);
        }
        Constructor<?>[] all = cls.getConstructors();
        if (all.length == 0) {
            throw new IllegalStateException("no public constructor on union arm " + className);
        }
        try {
            return all[0].newInstance(inner);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException("failed to construct union arm " + className, e);
        }
    }

    private static int outboundArm(byte[] valueBytes) {
        WireReader r = new WireReader(valueBytes);
        int arm = 0;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case OV_NULL, OV_STRING, OV_INT, OV_FLOAT, OV_BOOL, OV_CLASS, OV_ENUM,
                        OV_LITERAL, OV_LIST, OV_MAP, OV_UNION, OV_HANDLE, OV_MEDIA,
                        OV_PROMPT_AST, OV_UINT8ARRAY, OV_BIGINT, OV_TY, OV_TUPLE -> {
                    arm = field;
                    r.skipField(wire);
                }
                default -> r.skipField(wire);
            }
        }
        return arm;
    }

    private static byte[] outboundSub(byte[] valueBytes, int wantField) {
        WireReader r = new WireReader(valueBytes);
        byte[] found = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == wantField && wire == WireWriter.WIRE_LEN) {
                found = r.readBytes();
            } else {
                r.skipField(wire);
            }
        }
        return found;
    }

    private static byte[] extractUnionInner(byte[] valueBytes) {
        byte[] uvBytes = outboundSub(valueBytes, OV_UNION);
        return uvBytes == null ? null : unionInnerValue(new WireReader(uvBytes));
    }

    private static BamlType extractUnionSelectedType(byte[] valueBytes) {
        byte[] uvBytes = outboundSub(valueBytes, OV_UNION);
        if (uvBytes == null) {
            return null;
        }
        WireReader r = new WireReader(uvBytes);
        Integer selected = null;
        byte[] selfType = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == UNION_SELECTED_OPTION_INDEX) {
                selected = (int) r.readVarint();
            } else if (field == UNION_SELF_TYPE) {
                selfType = r.readBytes();
            } else {
                r.skipField(wire);
            }
        }
        if (selected == null || selfType == null) {
            return null;
        }
        BamlType selectedType = selfTypeOptionAt(selfType, selected);
        if (selectedType == null) {
            throw new BamlError(
                    "union selected option index " + selected + " is invalid for self_type",
                    List.of(), null);
        }
        return hostSelectedType(selectedType);
    }

    private static BamlType selfTypeOptionAt(byte[] selfTypeBytes, int selectedIndex) {
        WireReader ty = new WireReader(selfTypeBytes);
        while (ty.hasRemaining()) {
            int tag = ty.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field != TY_UNION) {
                ty.skipField(wire);
                continue;
            }
            WireReader union = ty.readMessage();
            int index = 0;
            while (union.hasRemaining()) {
                int optionTag = union.readTag();
                int optionField = WireReader.fieldOf(optionTag);
                int optionWire = WireReader.wireOf(optionTag);
                if (optionField == TY_UNION_OPTIONS) {
                    byte[] option = union.readBytes();
                    if (index == selectedIndex) {
                        return BamlType.fromWireTy(option);
                    }
                    index++;
                } else {
                    union.skipField(optionWire);
                }
            }
            return null;
        }
        return null;
    }

    private static BamlType hostSelectedType(BamlType selected) {
        while (selected.kind() == BamlType.Kind.OPTIONAL) {
            selected = selected.optionalInner();
        }
        return selected;
    }

    private static int indexOf(String[] arr, String want) {
        for (int i = 0; i < arr.length; i++) {
            if (arr[i].equals(want)) {
                return i;
            }
        }
        return -1;
    }

    private static String outboundClassFqn(byte[] valueBytes) {
        WireReader r = new WireReader(valueBytes);
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == OV_CLASS) {
                return classNameOf(r.readMessage());
            } else if (field == OV_UNION) {
                byte[] inner = unionInnerValue(r.readMessage());
                return inner == null ? null : outboundClassFqn(inner);
            } else {
                r.skipField(wire);
            }
        }
        return null;
    }

    private static String classNameOf(WireReader r) {
        String name = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == CLASS_NAME) {
                name = r.readString();
            } else {
                r.skipField(wire);
            }
        }
        return name;
    }

    private static byte[] unionInnerValue(WireReader r) {
        byte[] inner = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == UNION_VALUE) {
                inner = r.readBytes();
            } else {
                r.skipField(wire);
            }
        }
        return inner;
    }

    public static final int MAX_BIGINT_HEX_LEN = (1 << 28) / 4 + 2;

    public static BigInteger parseHexBigInt(String hex) {
        boolean negative = !hex.isEmpty() && hex.charAt(0) == '-';
        String magnitude = negative ? hex.substring(1) : hex;
        if (magnitude.length() > MAX_BIGINT_HEX_LEN) {
            throw new IllegalStateException(
                    "bigint hex exceeds the workspace cap ("
                            + magnitude.length() + " chars, limit " + MAX_BIGINT_HEX_LEN + ")");
        }
        if (magnitude.isEmpty() || !isStrictHex(magnitude)) {
            throw new IllegalStateException(
                    "invalid bigint hex string (" + hex.length() + " chars): " + preview(hex));
        }
        BigInteger value = new BigInteger(magnitude, 16);
        return negative ? value.negate() : value;
    }

    private static final int PREVIEW_CAP = 32;

    private static String preview(String s) {
        if (s.length() <= PREVIEW_CAP) {
            return s;
        }
        return s.substring(0, PREVIEW_CAP) + "… (+" + (s.length() - PREVIEW_CAP) + " more chars)";
    }

    private static boolean isStrictHex(String s) {
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            boolean hex =
                    (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
            if (!hex) {
                return false;
            }
        }
        return true;
    }

}
