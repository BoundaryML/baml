package baml_bridge;

import java.lang.ref.Cleaner;
import java.util.concurrent.atomic.AtomicBoolean;

public final class BamlHandle implements AutoCloseable {
    private static final Cleaner CLEANER = Cleaner.create();

    public static final int HANDLE_UNSPECIFIED = 0;
    public static final int FUNCTION_REF = 5;
    public static final int ADT_MEDIA_IMAGE = 6;
    public static final int ADT_MEDIA_AUDIO = 7;
    public static final int ADT_MEDIA_VIDEO = 8;
    public static final int ADT_MEDIA_PDF = 9;
    public static final int HOST_VALUE_CALLABLE = 15;
    public static final int HOST_VALUE_OPAQUE = 16;
    public static final int ADT_RUNTIME_VALUE = 18;

    static volatile java.util.function.LongConsumer releaseObserver;

    private final long key;
    private final int handleType;
    private final String classFqn;
    private final State state;
    private final Cleaner.Cleanable cleanable;

    private static final class State implements Runnable {
        private final long owned;
        private final AtomicBoolean released = new AtomicBoolean(false);

        State(long owned) {
            this.owned = owned;
        }

        @Override
        public void run() {
            if (!released.compareAndSet(false, true) || owned == 0) {
                return;
            }
            java.util.function.LongConsumer observer = releaseObserver;
            if (observer != null) {
                observer.accept(owned);
            }
            try {
                BamlFfi.nativeHandleRelease(owned);
            } catch (Throwable ignored) {
            }
        }
    }

    public BamlHandle(long key, int handleType) {
        this(key, handleType, null);
    }

    public BamlHandle(long key, int handleType, String classFqn) {
        this(key, handleType, classFqn, isHostValue(handleType) ? 0 : key);
    }

    private BamlHandle(long key, int handleType, String classFqn, long owned) {
        this.key = key;
        this.handleType = handleType;
        this.classFqn = classFqn;
        this.state = new State(owned);
        this.cleanable = CLEANER.register(this, state);
    }

    public static BamlHandle hostValue(long key, int handleType, String classFqn, long pin) {
        if (!isHostValue(handleType)) {
            throw new IllegalArgumentException("handle type " + handleType + " is not a host value");
        }
        return new BamlHandle(key, handleType, classFqn, pin);
    }

    public long key() {
        return key;
    }

    public int handleType() {
        return handleType;
    }

    public String classFqn() {
        return classFqn;
    }

    public long cloneKeyForWire() {
        if (state.released.get()) throw new IllegalStateException("handle is closed");
        if (isHostValue()) {
            HostCalls.sendAgain(key);
            return key;
        }
        long cloned;
        try {
            cloned = BamlFfi.nativeHandleClone(key);
        } catch (RuntimeException failure) {
            throw new baml_bridge.internal.ProtoWriter.WireFaultException(
                    "the Java bridge could not clone handle " + key + " for the wire: "
                            + failure.getMessage(),
                    failure);
        }
        baml_bridge.internal.EncodingScope.own(cloned, handleType);
        return cloned;
    }

    public BamlHandle cloneOwned() {
        if (state.released.get()) throw new IllegalStateException("handle is closed");
        if (isHostValue()) {
            long pin = state.owned == 0 ? 0 : BamlFfi.nativeHandleClone(state.owned);
            return new BamlHandle(key, handleType, classFqn, pin);
        }
        return new BamlHandle(BamlFfi.nativeHandleClone(key), handleType, classFqn);
    }

    public boolean isHostValue() {
        return isHostValue(handleType);
    }

    private static boolean isHostValue(int handleType) {
        return handleType == HOST_VALUE_CALLABLE || handleType == HOST_VALUE_OPAQUE;
    }

    @Override
    public void close() {
        cleanable.clean();
    }

    public static BamlHandle mediaFromUrl(int kind, int handleType, String url, String mimeType) {
        return new BamlHandle(BamlFfi.nativeMediaFromUrl(kind, url, mimeType), handleType);
    }

    public static BamlHandle mediaFromFileContent(
            int kind, int handleType, String file, String base64, String mimeType) {
        return new BamlHandle(
                BamlFfi.nativeMediaFromFileContent(kind, file, base64, mimeType), handleType);
    }

    public static BamlHandle mediaFromBase64(
            int kind, int handleType, String base64, String mimeType) {
        return new BamlHandle(BamlFfi.nativeMediaFromBase64(kind, base64, mimeType), handleType);
    }

    public String mediaUrl() {
        return BamlFfi.nativeMediaUrl(key);
    }

    public String mediaName() {
        return BamlFfi.nativeMediaName(key);
    }

    public String mediaBase64() {
        return BamlFfi.nativeMediaBase64(key);
    }

    public String mediaMimeType() {
        return BamlFfi.nativeMediaMimeType(key);
    }
}
