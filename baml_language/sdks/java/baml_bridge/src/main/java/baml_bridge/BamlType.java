package baml_bridge;

import baml_bridge.internal.WireReader;
import baml_bridge.internal.WireWriter;

import java.math.BigInteger;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.stream.Collectors;

public final class BamlType implements Comparable<BamlType> {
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
    private static final int TY_INTERFACE = 12;
    private static final int TY_ENUM_VARIANT = 13;
    private static final int TY_FUNCTION = 14;
    private static final int TY_META_TYPE = 17;
    private static final int TY_PROMPT_AST = 19;
    private static final int TY_NEVER = 24;
    private static final int TY_TUPLE = 25;
    private static final int MEDIA_KIND = 1;
    private static final int INTERFACE_NAME = 1;
    private static final int INTERFACE_TYPE_ARGS = 2;
    private static final int ENUM_VARIANT_NAME = 1;
    private static final int ENUM_VARIANT_VARIANT = 2;
    private static final int TYPE_ALIAS_NAME = 1;
    private static final int CLASS_LIVE = 3;
    private static final int CLASS_ANONYMOUS = 4;
    private static final int TYPE_ALIAS_LIVE = 3;
    private static final int TYPE_ALIAS_ANONYMOUS = 4;
    private static final int ENUM_LIVE = 2;
    private static final int ENUM_ANONYMOUS = 3;
    private static final int INTERFACE_LIVE = 4;
    private static final int INTERFACE_ANONYMOUS = 5;
    private static final int ENUM_VARIANT_LIVE = 3;
    private static final int ENUM_VARIANT_ANONYMOUS = 4;
    private static final int FUNCTION_PARAMS = 3;
    private static final int FUNCTION_RET = 4;
    private static final int FUNCTION_THROWS = 5;
    private static final int PARAM_NAME = 1;
    private static final int PARAM_TY = 2;
    private static final int PARAM_MODE = 3;
    private static final int PARAM_MODE_REQUIRED = 1;
    private static final int PARAM_MODE_OPTIONAL = 2;

    private static final int PRIM_KIND = 1;
    private static final int CLASS_NAME = 1;
    private static final int CLASS_TYPE_ARGS = 2;
    private static final int ENUM_NAME = 1;
    private static final int LIST_ITEM = 1;
    private static final int MAP_KEY = 1;
    private static final int MAP_VALUE = 2;
    private static final int OPT_INNER = 1;
    private static final int UNION_OPTIONS = 1;
    private static final int TUPLE_ITEMS = 1;

    private static final int LIT_STRING = 1;
    private static final int LIT_INT = 2;
    private static final int LIT_BOOL = 3;
    private static final int LIT_BIGINT = 4;
    private static final int LIT_FLOAT = 5;

    private static final int PRIM_STRING = 1;
    private static final int PRIM_INT = 2;
    private static final int PRIM_FLOAT = 3;
    private static final int PRIM_BOOL = 4;
    private static final int PRIM_NULL = 5;
    private static final int PRIM_BYTES = 6;
    private static final int PRIM_BIGINT = 7;

    public enum Kind {
        PRIMITIVE,
        CLASS,
        ENUM,
        LIST,
        MAP,
        OPTIONAL,
        UNION,
        TUPLE,
        LITERAL,
        TYPE_ALIAS,
        FUNCTION,
        ENUM_VARIANT,
        MEDIA,
        INTERFACE,
        NEVER,
        PROMPT_AST,
        TYPE,
        TYPEVAR,
        UNKNOWN,
        OPAQUE
    }

    public static final BamlType STRING = primitive(PRIM_STRING);
    public static final BamlType INT = primitive(PRIM_INT);
    public static final BamlType BIGINT = primitive(PRIM_BIGINT);
    public static final BamlType BOOL = primitive(PRIM_BOOL);
    public static final BamlType FLOAT = primitive(PRIM_FLOAT);
    public static final BamlType NEVER = new BamlType(Kind.NEVER, 0, null, List.of(), 0, null);

    public static final BamlType UNKNOWN =
            new BamlType(Kind.UNKNOWN, 0, null, List.of(), 0, null);
    public static final BamlType NULL = primitive(PRIM_NULL);
    public static final BamlType BYTES = primitive(PRIM_BYTES);
    public static final BamlType OPAQUE =
            new BamlType(Kind.OPAQUE, 0, null, List.of(), 0, null);
    public static final BamlType PROMPT_AST =
            new BamlType(Kind.PROMPT_AST, 0, null, List.of(), 0, null);
    public static final BamlType TYPE = new BamlType(Kind.TYPE, 0, null, List.of(), 0, null);

    private sealed interface RuntimeHead permits LiveHead, AnonymousHead {}

    private static final class LiveHead implements RuntimeHead {
        private final BamlHandle row;

        LiveHead(BamlHandle row) {
            this.row = row;
        }

        @Override
        public boolean equals(Object o) {
            return o instanceof LiveHead other && row.key() == other.row.key();
        }

        @Override
        public int hashCode() {
            return Long.hashCode(row.key());
        }
    }

    private record AnonymousHead(String label) implements RuntimeHead {}

    public record Param(String name, BamlType type, boolean optional) {
        public Param {
            Objects.requireNonNull(type, "type");
        }
    }

    private final Kind kind;
    private final int primitiveKind;
    private final String fqn;
    private final List<BamlType> children;
    private final List<Param> params;
    private final Class<?> hostInterface;
    private final int literalArm;
    private final Object literalValue;
    private final RuntimeHead runtimeHead;

    private BamlType(
            Kind kind,
            int primitiveKind,
            String fqn,
            List<BamlType> children,
            int literalArm,
            Object literalValue) {
        this(kind, primitiveKind, fqn, children, List.of(), null, literalArm, literalValue, null);
    }

    private BamlType(
            Kind kind,
            int primitiveKind,
            String fqn,
            List<BamlType> children,
            List<Param> params,
            Class<?> hostInterface,
            int literalArm,
            Object literalValue,
            RuntimeHead runtimeHead) {
        assert runtimeHead == null || (fqn == null && isNominal(kind)) : kind;
        this.kind = kind;
        this.primitiveKind = primitiveKind;
        this.fqn = fqn;
        this.children = children;
        this.params = params;
        this.hostInterface = hostInterface;
        this.literalArm = literalArm;
        this.literalValue = literalValue;
        this.runtimeHead = runtimeHead;
    }

    private static boolean isNominal(Kind kind) {
        return switch (kind) {
            case CLASS, ENUM, TYPE_ALIAS, INTERFACE, ENUM_VARIANT -> true;
            case PRIMITIVE, LIST, MAP, OPTIONAL, UNION, TUPLE, LITERAL, FUNCTION, MEDIA, NEVER,
                    PROMPT_AST, TYPE, TYPEVAR, UNKNOWN, OPAQUE -> false;
        };
    }

    private static BamlType primitive(int primitiveKind) {
        return new BamlType(Kind.PRIMITIVE, primitiveKind, null, List.of(), 0, null);
    }

    public static BamlType of(Class<?> type) {
        Objects.requireNonNull(type, "type");
        String classFqn = TypeRegistry.classFqnForJavaClass(type);
        if (classFqn != null) {
            return new BamlType(Kind.CLASS, 0, classFqn, List.of(), 0, null);
        }
        String enumFqn = TypeRegistry.enumFqnForJavaClass(type);
        if (enumFqn != null) {
            return new BamlType(Kind.ENUM, 0, enumFqn, List.of(), 0, null);
        }
        BamlType tupleType = TypeRegistry.tupleTypeForJavaClass(type);
        if (tupleType != null) {
            return tupleType;
        }
        throw new IllegalArgumentException(
                "not a registered BAML class, enum or tuple: " + type.getName()
                        + " (the generated type must be registered before a BamlType can name it)");
    }

    public static BamlType of(Class<?> type, BamlType... typeArgs) {
        Objects.requireNonNull(type, "type");
        Objects.requireNonNull(typeArgs, "typeArgs");
        String classFqn = TypeRegistry.classFqnForJavaClass(type);
        if (classFqn == null) {
            throw new IllegalArgumentException(
                    "not a registered BAML generic class: " + type.getName()
                            + " (only registered classes can be reified with type arguments)");
        }
        return new BamlType(Kind.CLASS, 0, classFqn, copyChildren("type argument", typeArgs), 0, null);
    }

    public static BamlType classByFqn(String bamlFqn) {
        Objects.requireNonNull(bamlFqn, "bamlFqn");
        return new BamlType(Kind.CLASS, 0, bamlFqn, List.of(), 0, null);
    }

    public static BamlType classByFqn(String bamlFqn, BamlType... typeArgs) {
        Objects.requireNonNull(bamlFqn, "bamlFqn");
        Objects.requireNonNull(typeArgs, "typeArgs");
        return new BamlType(Kind.CLASS, 0, bamlFqn, copyChildren("type argument", typeArgs), 0, null);
    }

    public static BamlType typeVar(String name) {
        Objects.requireNonNull(name, "name");
        return new BamlType(Kind.TYPEVAR, 0, name, List.of(), 0, null);
    }

    public static BamlType enumByFqn(String bamlFqn) {
        Objects.requireNonNull(bamlFqn, "bamlFqn");
        return new BamlType(Kind.ENUM, 0, bamlFqn, List.of(), 0, null);
    }

    public static BamlType enumVariant(String bamlFqn, String variant) {
        Objects.requireNonNull(bamlFqn, "bamlFqn");
        Objects.requireNonNull(variant, "variant");
        return new BamlType(Kind.ENUM_VARIANT, 0, bamlFqn, List.of(), 0, variant);
    }

    public static BamlType media(int kind) {
        if (kind < 1 || kind > 5) {
            throw new IllegalArgumentException("not a BamlTyMediaKind: " + kind);
        }
        return new BamlType(Kind.MEDIA, kind, null, List.of(), 0, null);
    }

    public static BamlType interfaceByFqn(String bamlFqn, BamlType... typeArgs) {
        Objects.requireNonNull(bamlFqn, "bamlFqn");
        Objects.requireNonNull(typeArgs, "typeArgs");
        return new BamlType(
                Kind.INTERFACE, 0, bamlFqn, copyChildren("type argument", typeArgs), 0, null);
    }

    public static BamlType typeAlias(String bamlFqn) {
        Objects.requireNonNull(bamlFqn, "bamlFqn");
        return new BamlType(Kind.TYPE_ALIAS, 0, bamlFqn, List.of(), 0, null);
    }

    public BamlType substitute(Map<String, BamlType> bindings) {
        return switch (kind) {
            case TYPEVAR -> bindings.getOrDefault(fqn, this);
            case PRIMITIVE, ENUM, ENUM_VARIANT, MEDIA, LITERAL, NEVER, PROMPT_AST, TYPE, TYPE_ALIAS, UNKNOWN, OPAQUE -> this;
            case CLASS, INTERFACE, LIST, MAP, OPTIONAL, UNION, TUPLE -> {
                List<BamlType> mapped = new ArrayList<>(children.size());
                for (BamlType child : children) {
                    mapped.add(child.substitute(bindings));
                }
                yield new BamlType(
                        kind, primitiveKind, fqn, List.copyOf(mapped), List.of(), null,
                        literalArm, literalValue, runtimeHead);
            }
            case FUNCTION -> {
                List<Param> mappedParams = new ArrayList<>(params.size());
                for (Param param : params) {
                    mappedParams.add(
                            new Param(param.name(), param.type().substitute(bindings), param.optional()));
                }
                yield new BamlType(
                        Kind.FUNCTION,
                        0,
                        null,
                        List.of(children.get(0).substitute(bindings), children.get(1).substitute(bindings)),
                        List.copyOf(mappedParams),
                        hostInterface,
                        0,
                        null,
                        null);
            }
        };
    }

    public static BamlType function(List<Param> params, BamlType ret, BamlType throwsType) {
        Objects.requireNonNull(params, "params");
        Objects.requireNonNull(ret, "ret");
        Objects.requireNonNull(throwsType, "throwsType");
        return new BamlType(
                Kind.FUNCTION, 0, null, List.of(ret, throwsType), List.copyOf(params), null, 0, null, null);
    }

    public static BamlType function(
            Class<?> hostInterface, List<Param> params, BamlType ret, BamlType throwsType) {
        Objects.requireNonNull(hostInterface, "hostInterface");
        Objects.requireNonNull(params, "params");
        Objects.requireNonNull(ret, "ret");
        Objects.requireNonNull(throwsType, "throwsType");
        if (!hostInterface.isInterface()) {
            throw new IllegalArgumentException(
                    "a callable's host type must be an interface, not " + hostInterface.getName());
        }
        return new BamlType(
                Kind.FUNCTION,
                0,
                null,
                List.of(ret, throwsType),
                List.copyOf(params),
                hostInterface,
                0,
                null,
                null);
    }

    public static BamlType list(BamlType item) {
        Objects.requireNonNull(item, "item");
        return new BamlType(Kind.LIST, 0, null, List.of(item), 0, null);
    }

    public static BamlType map(BamlType key, BamlType value) {
        Objects.requireNonNull(key, "key");
        Objects.requireNonNull(value, "value");
        return new BamlType(Kind.MAP, 0, null, List.of(key, value), 0, null);
    }

    public static BamlType optional(BamlType inner) {
        Objects.requireNonNull(inner, "inner");
        return new BamlType(Kind.OPTIONAL, 0, null, List.of(inner), 0, null);
    }

    public static BamlType union(BamlType... options) {
        Objects.requireNonNull(options, "options");
        return new BamlType(Kind.UNION, 0, null, copyChildren("union option", options), 0, null);
    }

    public static BamlType tuple(BamlType... items) {
        Objects.requireNonNull(items, "items");
        if (items.length == 0) {
            throw new IllegalArgumentException("a tuple type has at least one slot");
        }
        return new BamlType(Kind.TUPLE, 0, null, copyChildren("tuple slot", items), 0, null);
    }

    public static BamlType literalString(String value) {
        Objects.requireNonNull(value, "value");
        return new BamlType(Kind.LITERAL, 0, null, List.of(), LIT_STRING, value);
    }

    public static BamlType literalInt(long value) {
        return new BamlType(Kind.LITERAL, 0, null, List.of(), LIT_INT, value);
    }

    public static BamlType literalBool(boolean value) {
        return new BamlType(Kind.LITERAL, 0, null, List.of(), LIT_BOOL, value);
    }

    public static BamlType literalBigint(BigInteger value) {
        Objects.requireNonNull(value, "value");
        return new BamlType(Kind.LITERAL, 0, null, List.of(), LIT_BIGINT, value.toString());
    }

    public static BamlType literalFloat(String decimalText) {
        Objects.requireNonNull(decimalText, "decimalText");
        return new BamlType(Kind.LITERAL, 0, null, List.of(), LIT_FLOAT, decimalText);
    }

    private static List<BamlType> copyChildren(String what, BamlType[] tokens) {
        List<BamlType> args = new ArrayList<>(tokens.length);
        for (BamlType arg : tokens) {
            args.add(Objects.requireNonNull(arg, what));
        }
        return List.copyOf(args);
    }

    public byte[] toWireTy() {
        WireWriter ty = new WireWriter();
        switch (kind) {
            case PRIMITIVE -> {
                WireWriter prim = new WireWriter();
                prim.writeInt64(PRIM_KIND, primitiveKind);
                ty.writeMessage(TY_PRIMITIVE, prim.toByteArray());
            }
            case CLASS -> {
                WireWriter cls = new WireWriter();
                writeHead(cls, CLASS_NAME, CLASS_LIVE);
                for (BamlType arg : children) {
                    cls.writeMessage(CLASS_TYPE_ARGS, arg.toWireTy());
                }
                ty.writeMessage(TY_CLASS, cls.toByteArray());
            }
            case ENUM -> {
                WireWriter en = new WireWriter();
                writeHead(en, ENUM_NAME, ENUM_LIVE);
                ty.writeMessage(TY_ENUM, en.toByteArray());
            }
            case LIST -> {
                WireWriter lst = new WireWriter();
                lst.writeMessage(LIST_ITEM, children.get(0).toWireTy());
                ty.writeMessage(TY_LIST, lst.toByteArray());
            }
            case MAP -> {
                WireWriter mp = new WireWriter();
                mp.writeMessage(MAP_KEY, children.get(0).toWireTy());
                mp.writeMessage(MAP_VALUE, children.get(1).toWireTy());
                ty.writeMessage(TY_MAP, mp.toByteArray());
            }
            case OPTIONAL -> {
                WireWriter opt = new WireWriter();
                opt.writeMessage(OPT_INNER, children.get(0).toWireTy());
                ty.writeMessage(TY_OPTIONAL, opt.toByteArray());
            }
            case UNION -> {
                WireWriter un = new WireWriter();
                for (BamlType option : children) {
                    un.writeMessage(UNION_OPTIONS, option.toWireTy());
                }
                ty.writeMessage(TY_UNION, un.toByteArray());
            }
            case TUPLE -> {
                WireWriter tup = new WireWriter();
                for (BamlType item : children) {
                    tup.writeMessage(TUPLE_ITEMS, item.toWireTy());
                }
                ty.writeMessage(TY_TUPLE, tup.toByteArray());
            }
            case LITERAL -> ty.writeMessage(TY_LITERAL, literalToWire());
            case TYPE_ALIAS -> {
                WireWriter alias = new WireWriter();
                writeHead(alias, TYPE_ALIAS_NAME, TYPE_ALIAS_LIVE);
                ty.writeMessage(TY_TYPE_ALIAS, alias.toByteArray());
            }
            case NEVER -> ty.writeMessage(TY_NEVER, new byte[0]);
            case UNKNOWN -> ty.writeMessage(TY_UNKNOWN, new byte[0]);
            case PROMPT_AST -> ty.writeMessage(TY_PROMPT_AST, new byte[0]);
            case TYPE -> ty.writeMessage(TY_META_TYPE, new byte[0]);
            case ENUM_VARIANT -> {
                WireWriter variant = new WireWriter();
                writeHead(variant, ENUM_VARIANT_NAME, ENUM_VARIANT_LIVE);
                variant.writeString(ENUM_VARIANT_VARIANT, (String) literalValue);
                ty.writeMessage(TY_ENUM_VARIANT, variant.toByteArray());
            }
            case MEDIA -> {
                WireWriter media = new WireWriter();
                media.writeInt64(MEDIA_KIND, primitiveKind);
                ty.writeMessage(TY_MEDIA, media.toByteArray());
            }
            case INTERFACE -> {
                WireWriter iface = new WireWriter();
                writeHead(iface, INTERFACE_NAME, INTERFACE_LIVE);
                for (BamlType arg : children) {
                    iface.writeMessage(INTERFACE_TYPE_ARGS, arg.toWireTy());
                }
                ty.writeMessage(TY_INTERFACE, iface.toByteArray());
            }
            case FUNCTION -> {
                WireWriter fn = new WireWriter();
                for (Param param : params) {
                    WireWriter p = new WireWriter();
                    if (param.name() != null) {
                        p.writeString(PARAM_NAME, param.name());
                    }
                    p.writeMessage(PARAM_TY, param.type().toWireTy());
                    p.writeInt64(PARAM_MODE, param.optional() ? PARAM_MODE_OPTIONAL : PARAM_MODE_REQUIRED);
                    fn.writeMessage(FUNCTION_PARAMS, p.toByteArray());
                }
                fn.writeMessage(FUNCTION_RET, children.get(0).toWireTy());
                fn.writeMessage(FUNCTION_THROWS, children.get(1).toWireTy());
                ty.writeMessage(TY_FUNCTION, fn.toByteArray());
            }
            case TYPEVAR, OPAQUE -> throw new IllegalStateException(
                    "cannot encode a decode-only BamlType to the wire: " + this
                            + " (" + kind + " is a host-side decode hint, never an encoded type)");
        }
        return ty.toByteArray();
    }

    private void writeHead(WireWriter head, int nameField, int liveField) {
        if (fqn != null) {
            head.writeString(nameField, fqn);
            return;
        }
        if (runtimeHead instanceof LiveHead live) {
            head.writeInt64(liveField, live.row.cloneKeyForWire());
            return;
        }
        AnonymousHead anonymous = (AnonymousHead) runtimeHead;
        throw new IllegalArgumentException(
                "the declaration " + anonymous.label() + " has no reference a request could"
                        + " state; pass a type the engine returned with it");
    }

    public boolean isStatable() {
        if (kind == Kind.TYPEVAR || kind == Kind.OPAQUE || runtimeHead instanceof AnonymousHead) {
            return false;
        }
        return children.stream().allMatch(BamlType::isStatable)
                && params.stream().allMatch(param -> param.type().isStatable());
    }

    private byte[] literalToWire() {
        WireWriter lit = new WireWriter();
        switch (literalArm) {
            case LIT_STRING -> lit.writeString(LIT_STRING, (String) literalValue);
            case LIT_INT -> lit.writeInt64(LIT_INT, (Long) literalValue);
            case LIT_BOOL -> lit.writeBool(LIT_BOOL, (Boolean) literalValue);
            case LIT_BIGINT -> lit.writeString(LIT_BIGINT, (String) literalValue);
            case LIT_FLOAT -> lit.writeString(LIT_FLOAT, (String) literalValue);
            default -> throw new IllegalStateException("unreachable literal arm: " + literalArm);
        }
        return lit.toByteArray();
    }

    public static BamlType fromWireTy(byte[] bamlTyBytes) {
        return read(new WireReader(bamlTyBytes), Position.ANNOTATION);
    }

    public static BamlType adoptWireTy(byte[] bamlTyBytes) {
        BamlType adopted = read(new WireReader(bamlTyBytes), Position.HELD);
        if (adopted == null) {
            throw new IllegalStateException(
                    "the engine returned a type value the Java bridge cannot represent");
        }
        return adopted;
    }

    private enum Position {
        ANNOTATION,
        HELD
    }

    private static BamlType read(WireReader r, Position position) {
        BamlType result = null;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case TY_PRIMITIVE -> result = primitiveFromWire(r.readMessage());
                case TY_CLASS -> result = withArgsFromWire(
                        Kind.CLASS, r.readMessage(), CLASS_NAME, CLASS_LIVE, CLASS_ANONYMOUS,
                        CLASS_TYPE_ARGS, position);
                case TY_ENUM -> result = withArgsFromWire(
                        Kind.ENUM, r.readMessage(), ENUM_NAME, ENUM_LIVE, ENUM_ANONYMOUS, 0, position);
                case TY_LIST -> result = listFromWire(r.readMessage(), position);
                case TY_MAP -> result = mapFromWire(r.readMessage(), position);
                case TY_OPTIONAL -> result = optionalFromWire(r.readMessage(), position);
                case TY_UNION -> result = unionFromWire(r.readMessage(), position);
                case TY_TUPLE -> result = tupleFromWire(r.readMessage(), position);
                case TY_LITERAL -> result = literalFromWire(r.readMessage());
                case TY_TYPE_ALIAS -> result = withArgsFromWire(
                        Kind.TYPE_ALIAS, r.readMessage(), TYPE_ALIAS_NAME, TYPE_ALIAS_LIVE,
                        TYPE_ALIAS_ANONYMOUS, 0, position);
                case TY_NEVER -> {
                    r.readBytes();
                    result = NEVER;
                }
                case TY_UNKNOWN -> {
                    r.readBytes();
                    result = UNKNOWN;
                }
                case TY_PROMPT_AST -> {
                    r.readBytes();
                    result = PROMPT_AST;
                }
                case TY_META_TYPE -> {
                    r.readBytes();
                    result = TYPE;
                }
                case TY_FUNCTION -> result = functionFromWire(r.readMessage(), position);
                case TY_ENUM_VARIANT -> result = enumVariantFromWire(r.readMessage(), position);
                case TY_MEDIA -> result = mediaFromWire(r.readMessage());
                case TY_INTERFACE -> result = withArgsFromWire(
                        Kind.INTERFACE, r.readMessage(), INTERFACE_NAME, INTERFACE_LIVE,
                        INTERFACE_ANONYMOUS, INTERFACE_TYPE_ARGS, position);
                default -> r.skipField(wire);
            }
        }
        return result;
    }

    private static final class HeadReader {
        String name;
        RuntimeHead runtime;
        boolean outOfGrammar;

        boolean read(WireReader msg, int field, int nameField, int liveField, int anonymousField, Position position) {
            if (field == nameField) {
                name = msg.readString();
            } else if (field == liveField) {
                long key = msg.readVarint();
                if (position == Position.HELD) {
                    runtime = new LiveHead(new BamlHandle(key, BamlHandle.HANDLE_UNSPECIFIED));
                } else {
                    outOfGrammar = true;
                }
            } else if (field == anonymousField) {
                runtime = new AnonymousHead(msg.readString());
            } else {
                return false;
            }
            return true;
        }

        boolean present() {
            return !outOfGrammar && (name != null || runtime != null);
        }
    }

    private static BamlType withArgsFromWire(
            Kind kind,
            WireReader msg,
            int nameField,
            int liveField,
            int anonymousField,
            int argsField,
            Position position) {
        HeadReader head = new HeadReader();
        List<BamlType> args = new ArrayList<>();
        boolean argOutOfGrammar = false;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (head.read(msg, field, nameField, liveField, anonymousField, position)) {
                continue;
            }
            if (argsField != 0 && field == argsField) {
                BamlType arg = read(msg.readMessage(), position);
                if (arg == null) {
                    argOutOfGrammar = true;
                } else {
                    args.add(arg);
                }
            } else {
                msg.skipField(wire);
            }
        }
        if (!head.present() || argOutOfGrammar) {
            return null;
        }
        return new BamlType(
                kind, 0, head.name, List.copyOf(args), List.of(), null, 0, null, head.runtime);
    }

    private static BamlType enumVariantFromWire(WireReader msg, Position position) {
        HeadReader head = new HeadReader();
        String variant = null;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (head.read(msg, field, ENUM_VARIANT_NAME, ENUM_VARIANT_LIVE, ENUM_VARIANT_ANONYMOUS, position)) {
                continue;
            }
            if (field == ENUM_VARIANT_VARIANT) {
                variant = msg.readString();
            } else {
                msg.skipField(wire);
            }
        }
        if (!head.present() || variant == null) {
            return null;
        }
        return new BamlType(
                Kind.ENUM_VARIANT, 0, head.name, List.of(), List.of(), null, 0, variant, head.runtime);
    }

    private static BamlType mediaFromWire(WireReader msg) {
        int kind = 0;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            if (WireReader.fieldOf(tag) == MEDIA_KIND) {
                kind = (int) msg.readVarint();
            } else {
                msg.skipField(WireReader.wireOf(tag));
            }
        }
        return kind < 1 || kind > 5 ? null : media(kind);
    }

    private static BamlType functionFromWire(WireReader msg, Position position) {
        List<Param> params = new ArrayList<>();
        BamlType ret = null;
        BamlType throwsType = null;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case FUNCTION_PARAMS -> {
                    Param param = paramFromWire(msg.readMessage(), position);
                    if (param == null) {
                        return null;
                    }
                    params.add(param);
                }
                case FUNCTION_RET -> ret = read(msg.readMessage(), position);
                case FUNCTION_THROWS -> throwsType = read(msg.readMessage(), position);
                default -> msg.skipField(wire);
            }
        }
        if (ret == null || throwsType == null) {
            return null;
        }
        return function(params, ret, throwsType);
    }

    private static Param paramFromWire(WireReader msg, Position position) {
        String name = null;
        BamlType type = null;
        boolean optional = false;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case PARAM_NAME -> name = msg.readString();
                case PARAM_TY -> type = read(msg.readMessage(), position);
                case PARAM_MODE -> optional = msg.readVarint() == PARAM_MODE_OPTIONAL;
                default -> msg.skipField(wire);
            }
        }
        return type == null ? null : new Param(name, type, optional);
    }

    private static BamlType primitiveFromWire(WireReader msg) {
        long kind = 0;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            if (WireReader.fieldOf(tag) == PRIM_KIND) {
                kind = msg.readVarint();
            } else {
                msg.skipField(WireReader.wireOf(tag));
            }
        }
        return switch ((int) kind) {
            case PRIM_STRING -> STRING;
            case PRIM_INT -> INT;
            case PRIM_FLOAT -> FLOAT;
            case PRIM_BOOL -> BOOL;
            case PRIM_BIGINT -> BIGINT;
            case PRIM_NULL -> NULL;
            case PRIM_BYTES -> BYTES;
            default -> null;
        };
    }

    private static BamlType listFromWire(WireReader msg, Position position) {
        BamlType item = readSingleChild(msg, LIST_ITEM, position);
        return item == null ? null : new BamlType(Kind.LIST, 0, null, List.of(item), 0, null);
    }

    private static BamlType mapFromWire(WireReader msg, Position position) {
        BamlType key = null;
        BamlType value = null;
        boolean childOutOfGrammar = false;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case MAP_KEY -> {
                    key = read(msg.readMessage(), position);
                    childOutOfGrammar |= key == null;
                }
                case MAP_VALUE -> {
                    value = read(msg.readMessage(), position);
                    childOutOfGrammar |= value == null;
                }
                default -> msg.skipField(wire);
            }
        }
        if (key == null || value == null || childOutOfGrammar) {
            return null;
        }
        return new BamlType(Kind.MAP, 0, null, List.of(key, value), 0, null);
    }

    private static BamlType optionalFromWire(WireReader msg, Position position) {
        BamlType inner = readSingleChild(msg, OPT_INNER, position);
        return inner == null ? null : new BamlType(Kind.OPTIONAL, 0, null, List.of(inner), 0, null);
    }

    private static BamlType unionFromWire(WireReader msg, Position position) {
        List<BamlType> options = new ArrayList<>();
        boolean optionOutOfGrammar = false;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == UNION_OPTIONS) {
                BamlType option = read(msg.readMessage(), position);
                if (option == null) {
                    optionOutOfGrammar = true;
                } else {
                    options.add(option);
                }
            } else {
                msg.skipField(wire);
            }
        }
        if (optionOutOfGrammar) {
            return null;
        }
        return new BamlType(Kind.UNION, 0, null, List.copyOf(options), 0, null);
    }

    private static BamlType tupleFromWire(WireReader msg, Position position) {
        List<BamlType> items = new ArrayList<>();
        boolean itemOutOfGrammar = false;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == TUPLE_ITEMS) {
                BamlType item = read(msg.readMessage(), position);
                if (item == null) {
                    itemOutOfGrammar = true;
                } else {
                    items.add(item);
                }
            } else {
                msg.skipField(wire);
            }
        }
        if (itemOutOfGrammar || items.isEmpty()) {
            return null;
        }
        return new BamlType(Kind.TUPLE, 0, null, List.copyOf(items), 0, null);
    }

    private static BamlType readSingleChild(WireReader msg, int fieldNumber, Position position) {
        BamlType child = null;
        boolean outOfGrammar = false;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            if (field == fieldNumber) {
                child = read(msg.readMessage(), position);
                outOfGrammar = child == null;
            } else {
                msg.skipField(wire);
            }
        }
        return outOfGrammar ? null : child;
    }

    private static BamlType literalFromWire(WireReader msg) {
        int arm = 0;
        Object value = null;
        while (msg.hasRemaining()) {
            int tag = msg.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            switch (field) {
                case LIT_STRING -> {
                    arm = LIT_STRING;
                    value = msg.readString();
                }
                case LIT_INT -> {
                    arm = LIT_INT;
                    value = msg.readVarint();
                }
                case LIT_BOOL -> {
                    arm = LIT_BOOL;
                    value = msg.readVarint() != 0;
                }
                case LIT_BIGINT -> {
                    arm = LIT_BIGINT;
                    value = msg.readString();
                }
                case LIT_FLOAT -> {
                    arm = LIT_FLOAT;
                    value = msg.readString();
                }
                default -> msg.skipField(wire);
            }
        }
        return arm == 0 ? null : new BamlType(Kind.LITERAL, 0, null, List.of(), arm, value);
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) {
            return true;
        }
        if (!(o instanceof BamlType other)) {
            return false;
        }
        return kind == other.kind
                && primitiveKind == other.primitiveKind
                && literalArm == other.literalArm
                && Objects.equals(fqn, other.fqn)
                && Objects.equals(literalValue, other.literalValue)
                && Objects.equals(runtimeHead, other.runtimeHead)
                && children.equals(other.children)
                && params.equals(other.params);
    }

    @Override
    public int hashCode() {
        return Objects.hash(kind, primitiveKind, fqn, runtimeHead, children, params, literalArm, literalValue);
    }

    @Override
    public int compareTo(BamlType o) {
        int c = Integer.compare(kind.ordinal(), o.kind.ordinal());
        if (c != 0) {
            return c;
        }
        c = Integer.compare(primitiveKind, o.primitiveKind);
        if (c != 0) {
            return c;
        }
        c = compareNullable(fqn, o.fqn);
        if (c != 0) {
            return c;
        }
        c = compareRuntimeHeads(runtimeHead, o.runtimeHead);
        if (c != 0) {
            return c;
        }
        c = Integer.compare(literalArm, o.literalArm);
        if (c != 0) {
            return c;
        }
        c = compareLiteralValue(literalValue, o.literalValue);
        if (c != 0) {
            return c;
        }
        int n = Math.min(children.size(), o.children.size());
        for (int i = 0; i < n; i++) {
            c = children.get(i).compareTo(o.children.get(i));
            if (c != 0) {
                return c;
            }
        }
        c = Integer.compare(children.size(), o.children.size());
        if (c != 0) {
            return c;
        }
        int m = Math.min(params.size(), o.params.size());
        for (int i = 0; i < m; i++) {
            Param a = params.get(i);
            Param b = o.params.get(i);
            c = compareNullable(a.name(), b.name());
            if (c != 0) {
                return c;
            }
            c = Boolean.compare(a.optional(), b.optional());
            if (c != 0) {
                return c;
            }
            c = a.type().compareTo(b.type());
            if (c != 0) {
                return c;
            }
        }
        return Integer.compare(params.size(), o.params.size());
    }

    private static int compareRuntimeHeads(RuntimeHead a, RuntimeHead b) {
        int c = Integer.compare(runtimeHeadRank(a), runtimeHeadRank(b));
        if (c != 0) {
            return c;
        }
        if (a instanceof LiveHead la && b instanceof LiveHead lb) {
            return Long.compare(la.row.key(), lb.row.key());
        }
        if (a instanceof AnonymousHead aa && b instanceof AnonymousHead ab) {
            return aa.label().compareTo(ab.label());
        }
        return 0;
    }

    private static int runtimeHeadRank(RuntimeHead head) {
        if (head == null) {
            return 0;
        }
        return head instanceof LiveHead ? 1 : 2;
    }

    private static int compareNullable(String a, String b) {
        if (a == null) {
            return b == null ? 0 : -1;
        }
        return b == null ? 1 : a.compareTo(b);
    }

    private static int compareLiteralValue(Object a, Object b) {
        if (a == null) {
            return b == null ? 0 : -1;
        }
        if (b == null) {
            return 1;
        }
        @SuppressWarnings("unchecked")
        Comparable<Object> ca = (Comparable<Object>) a;
        return ca.compareTo(b);
    }

    private String headName() {
        if (fqn != null) {
            return fqn;
        }
        if (runtimeHead instanceof LiveHead live) {
            return "<runtime declaration " + live.row.key() + ">";
        }
        return ((AnonymousHead) runtimeHead).label();
    }

    @Override
    public String toString() {
        return switch (kind) {
            case PRIMITIVE -> switch (primitiveKind) {
                case PRIM_INT -> "int";
                case PRIM_STRING -> "string";
                case PRIM_BOOL -> "bool";
                case PRIM_FLOAT -> "float";
                case PRIM_BIGINT -> "bigint";
                case PRIM_NULL -> "null";
                case PRIM_BYTES -> "uint8array";
                default -> "primitive(" + primitiveKind + ")";
            };
            case ENUM -> headName();
            case CLASS -> children.isEmpty()
                    ? headName()
                    : headName() + children.stream()
                            .map(BamlType::toString)
                            .collect(Collectors.joining(", ", "<", ">"));
            case LIST -> children.get(0) + "[]";
            case MAP -> "map<" + children.get(0) + ", " + children.get(1) + ">";
            case OPTIONAL -> children.get(0) + "?";
            case UNION -> children.stream()
                    .map(BamlType::toString)
                    .collect(Collectors.joining(" | "));
            case TUPLE -> children.size() == 1
                    ? "(" + children.get(0) + ",)"
                    : children.stream()
                            .map(BamlType::toString)
                            .collect(Collectors.joining(", ", "(", ")"));
            case LITERAL -> literalArm == LIT_STRING
                    ? "\"" + literalValue + "\""
                    : String.valueOf(literalValue);
            case TYPE_ALIAS -> headName();
            case FUNCTION -> {
                StringBuilder out = new StringBuilder("(");
                for (int i = 0; i < params.size(); i++) {
                    Param param = params.get(i);
                    if (i > 0) {
                        out.append(", ");
                    }
                    if (param.name() != null) {
                        out.append(param.name()).append(": ");
                    }
                    out.append(param.type());
                    if (param.optional()) {
                        out.append(" = ...");
                    }
                }
                yield out.append(") -> ")
                        .append(children.get(0))
                        .append(" throws ")
                        .append(children.get(1))
                        .toString();
            }
            case ENUM_VARIANT -> headName() + "." + literalValue;
            case MEDIA -> switch (primitiveKind) {
                case 1 -> "image";
                case 2 -> "audio";
                case 3 -> "video";
                case 4 -> "pdf";
                default -> "media";
            };
            case INTERFACE -> children.isEmpty()
                    ? headName()
                    : headName() + "<" + children.stream().map(BamlType::toString).collect(java.util.stream.Collectors.joining(", ")) + ">";
            case NEVER -> "never";
            case PROMPT_AST -> "prompt";
            case TYPE -> "type";
            case TYPEVAR -> fqn;
            case UNKNOWN -> "unknown";
            case OPAQUE -> "<opaque>";
        };
    }

    public Kind kind() {
        return kind;
    }

    public String fqn() {
        return fqn;
    }

    public boolean isInt() {
        return kind == Kind.PRIMITIVE && primitiveKind == PRIM_INT;
    }

    public boolean isBigint() {
        return kind == Kind.PRIMITIVE && primitiveKind == PRIM_BIGINT;
    }

    public boolean isString() {
        return kind == Kind.PRIMITIVE && primitiveKind == PRIM_STRING;
    }

    public boolean isBool() {
        return kind == Kind.PRIMITIVE && primitiveKind == PRIM_BOOL;
    }

    public boolean isFloat() {
        return kind == Kind.PRIMITIVE && primitiveKind == PRIM_FLOAT;
    }

    public boolean isWildcard() {
        return kind == Kind.UNKNOWN || kind == Kind.TYPEVAR || kind == Kind.OPAQUE;
    }

    public BamlType listItem() {
        return children.get(0);
    }

    public BamlType mapKey() {
        return children.get(0);
    }

    public BamlType mapValue() {
        return children.get(1);
    }

    public BamlType optionalInner() {
        return children.get(0);
    }

    public List<BamlType> unionOptions() {
        return children;
    }

    public List<BamlType> tupleItems() {
        return children;
    }

    public List<BamlType> classTypeArgs() {
        return children;
    }

    public List<Param> functionParams() {
        return params;
    }

    public BamlType functionReturn() {
        return children.get(0);
    }

    public BamlType functionThrows() {
        return children.get(1);
    }

    public Class<?> functionHostInterface() {
        return hostInterface;
    }

    public String literalBase() {
        return switch (literalArm) {
            case LIT_STRING -> "string";
            case LIT_INT -> "int";
            case LIT_BOOL -> "bool";
            case LIT_BIGINT -> "bigint";
            case LIT_FLOAT -> "float";
            default -> "?";
        };
    }

    public boolean matchesStructural(BamlType wire) {
        if (wire != null && wire.kind == Kind.OPTIONAL) {
            return matchesStructural(wire.children.get(0));
        }
        if (wire != null && wire.kind == Kind.UNION && wire.children.contains(NULL)) {
            List<BamlType> rest = wire.children.stream().filter(option -> !option.equals(NULL)).toList();
            if (rest.isEmpty()) {
                return matchesStructural(NULL);
            }
            return matchesStructural(rest.size() == 1 ? rest.get(0) : union(rest.toArray(new BamlType[0])));
        }
        if (isWildcard()) {
            return true;
        }
        if (wire == null) {
            return false;
        }
        return switch (kind) {
            case PRIMITIVE -> wire.kind == Kind.PRIMITIVE && primitiveKind == wire.primitiveKind;
            case CLASS, ENUM, TYPE_ALIAS -> (wire.kind == Kind.CLASS
                            || wire.kind == Kind.ENUM
                            || wire.kind == Kind.TYPE_ALIAS)
                    && Objects.equals(fqn, wire.fqn);
            case LIST -> wire.kind == Kind.LIST
                    && children.get(0).matchesStructural(wire.children.get(0));
            case MAP -> wire.kind == Kind.MAP
                    && children.get(0).matchesStructural(wire.children.get(0))
                    && children.get(1).matchesStructural(wire.children.get(1));
            case OPTIONAL -> children.get(0).matchesStructural(wire);
            case LITERAL -> wire.kind == Kind.LITERAL
                    && literalArm == wire.literalArm
                    && Objects.equals(literalValue, wire.literalValue);
            case UNION -> children.stream().anyMatch(opt -> opt.matchesStructural(wire));
            case TUPLE -> wire.kind == Kind.TUPLE
                    && children.size() == wire.children.size()
                    && java.util.stream.IntStream.range(0, children.size())
                            .allMatch(i -> children.get(i).matchesStructural(wire.children.get(i)));
            default -> false;
        };
    }
}
