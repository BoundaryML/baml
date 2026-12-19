package baml_bridge.internal;

public final class WireDepth {
    public static final int WIRE_NESTING_LIMIT = 100;

    public static final int ARGUMENT_DEPTH = 2;

    public static final int RESULT_DEPTH = 1;

    private WireDepth() {}

    public enum Root {
        ARGUMENT(ARGUMENT_DEPTH),
        RESULT(RESULT_DEPTH);

        private final int enclosing;

        Root(int enclosing) {
            this.enclosing = enclosing;
        }

        public boolean admits(int depth) {
            return enclosing + depth <= WIRE_NESTING_LIMIT;
        }
    }

    public static int inboundValueDepth(byte[] inboundValue) {
        return depth(Message.INBOUND_VALUE, new WireReader(inboundValue));
    }

    public static int bamlTyDepth(byte[] bamlTy) {
        return depth(Message.BAML_TY, new WireReader(bamlTy));
    }

    private static int depth(Message message, WireReader r) {
        int deepest = 0;
        while (r.hasRemaining()) {
            int tag = r.readTag();
            int field = WireReader.fieldOf(tag);
            int wire = WireReader.wireOf(tag);
            Message child = wire == WireWriter.WIRE_LEN ? message.child(field) : null;
            if (child == null) {
                r.skipField(wire);
            } else {
                deepest = Math.max(deepest, 1 + depth(child, r.readMessage()));
            }
        }
        return deepest;
    }

    private enum Message {
        INBOUND_VALUE,
        INBOUND_LIST,
        INBOUND_MAP,
        INBOUND_ENTRY,
        INBOUND_CLASS,
        LEAF,
        BAML_TY,
        TY_WITH_ARGS,
        TY_ITEMS,
        TY_INTERFACE,
        TY_ASSOCIATED_BINDING,
        TY_FUNCTION,
        TY_FUNCTION_PARAM,
        TY_PAIR,
        MEDIA,
        PROMPT,
        PROMPT_MESSAGE,
        PROMPT_MULTIPLE,
        PROMPT_SIMPLE,
        PROMPT_SIMPLE_MULTIPLE;

        Message child(int field) {
            return switch (this) {
                case INBOUND_VALUE -> switch (field) {
                    case 1, 13 -> BAML_TY;
                    case 6 -> INBOUND_LIST;
                    case 7 -> INBOUND_MAP;
                    case 8 -> INBOUND_CLASS;
                    case 9, 10 -> LEAF;
                    case 15 -> MEDIA;
                    case 16 -> PROMPT;
                    default -> null;
                };
                case INBOUND_LIST -> field == 1 ? INBOUND_VALUE : null;
                case INBOUND_MAP -> field == 1 ? INBOUND_ENTRY : null;
                case INBOUND_ENTRY -> switch (field) {
                    case 5 -> LEAF;
                    case 6 -> INBOUND_VALUE;
                    default -> null;
                };
                case INBOUND_CLASS -> field == 2 ? INBOUND_ENTRY : null;
                case LEAF -> null;
                case BAML_TY -> switch (field) {
                    case 2, 9 -> TY_WITH_ARGS;
                    case 4, 6, 7 -> TY_ITEMS;
                    case 5, 15, 23 -> TY_PAIR;
                    case 12 -> TY_INTERFACE;
                    case 14 -> TY_FUNCTION;
                    case 1, 3, 8, 10, 11, 13, 16, 17, 18, 19, 22, 24 -> LEAF;
                    default -> null;
                };
                case TY_WITH_ARGS -> field == 2 ? BAML_TY : null;
                case TY_ITEMS -> field == 1 ? BAML_TY : null;
                case TY_PAIR -> field == 1 || field == 2 ? BAML_TY : null;
                case TY_INTERFACE -> switch (field) {
                    case 2 -> BAML_TY;
                    case 3 -> TY_ASSOCIATED_BINDING;
                    default -> null;
                };
                case TY_ASSOCIATED_BINDING, TY_FUNCTION_PARAM -> field == 2 ? BAML_TY : null;
                case TY_FUNCTION -> switch (field) {
                    case 3 -> TY_FUNCTION_PARAM;
                    case 4, 5 -> BAML_TY;
                    default -> null;
                };
                case MEDIA -> field == 6 ? LEAF : null;
                case PROMPT -> switch (field) {
                    case 1 -> PROMPT_SIMPLE;
                    case 2 -> PROMPT_MESSAGE;
                    case 3 -> PROMPT_MULTIPLE;
                    default -> null;
                };
                case PROMPT_MESSAGE -> field == 2 ? PROMPT_SIMPLE : null;
                case PROMPT_MULTIPLE -> field == 1 ? PROMPT : null;
                case PROMPT_SIMPLE -> switch (field) {
                    case 2 -> MEDIA;
                    case 3 -> PROMPT_SIMPLE_MULTIPLE;
                    default -> null;
                };
                case PROMPT_SIMPLE_MULTIPLE -> field == 1 ? PROMPT_SIMPLE : null;
            };
        }
    }
}
