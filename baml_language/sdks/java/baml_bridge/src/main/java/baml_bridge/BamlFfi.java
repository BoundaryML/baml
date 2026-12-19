package baml_bridge;

import baml_bridge.internal.BamlTraceback;
import baml_bridge.internal.EncodingScope;
import baml_bridge.internal.NativeLibraryLoader;
import baml_bridge.internal.ProtoReader;
import baml_bridge.internal.ProtoWriter;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Proxy;
import java.util.Map;
import java.util.Objects;
import java.util.concurrent.CancellationException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicLong;

public final class BamlFfi {
    public static final String LIB_ENV_VAR = "BAML_BRIDGE_PATH";
    public static final String LIB_PROPERTY = "baml.bridge.lib";

    private static final ConcurrentHashMap<Long, CompletableFuture<byte[]>> PENDING =
            new ConcurrentHashMap<>();

    private static final String CANCELLED_PANIC_CLASS = "baml.panics.Cancelled";

    private static final ExecutorService HOST_DISPATCH_EXECUTOR =
            Executors.newCachedThreadPool(hostDispatchThreadFactory());

    private static ThreadFactory hostDispatchThreadFactory() {
        AtomicLong seq = new AtomicLong(0);
        return runnable -> {
            Thread t = new Thread(runnable, "baml-host-dispatch-" + seq.getAndIncrement());
            t.setDaemon(true);
            return t;
        };
    }

    static {
        NativeLibraryLoader.load(LIB_PROPERTY, LIB_ENV_VAR);
        Runtime.getRuntime()
                .addShutdownHook(new Thread(BamlFfi::nativeShutdownRuntime, "baml-runtime-shutdown"));
    }

    private BamlFfi() {}

    static native void nativeInitFromBytecode(
            byte[] bytecode,
            String embeddedBamlToml,
            String bridgeRuntimeVersion,
            String toolchainVersion);

    static native void nativeShutdownRuntime();

    public static void shutdownRuntime() {
        nativeShutdownRuntime();
    }

    static native byte[] nativeCallSync(byte[] encodedCallFunctionArgs);

    static native void nativeCallAsync(long callId, byte[] encodedCallFunctionArgs);

    static native long nativeNewCallId();
    static native boolean nativeReleaseCallId(long callId);
    static native long nativeInvocationClockNs(long callId);
    static native InvocationOptions.TracePayload nativeTraceSelection(long callId, long key);
    static native byte[] nativeInvocationContext(long state);
    public static Object currentTraceContext(BamlType descriptor) { return ProtoReader.decodeWithDesc(nativeInvocationContext(baml_bridge.internal.InvocationFrames.currentState()), descriptor, false); }
    private static byte[] prepareInvocation(long callId, InvocationOptions options) {
        options = options == null ? InvocationOptions.EMPTY : options;
        Long timeout = options.timeoutMs();
        if (timeout != null && (timeout < 0 || timeout > 2147483647L)) throw new IllegalArgumentException("timeoutMs must be between 0 and 2147483647");
        var writer = new baml_bridge.internal.WireWriter();
        writer.writeInt64(4, baml_bridge.internal.InvocationFrames.currentState());
        writer.writeInt64(5, callId);
        if (timeout != null) writer.writeInt64(3, Math.addExact(nativeInvocationClockNs(callId), Math.multiplyExact(timeout, 1000000L)));
        if (options.trace() != null) {
            var trace = nativeTraceSelection(callId, options.trace().key());
            baml_bridge.internal.EncodingScope.own(trace.reservation(), 20);
            writer.writeMessage(1, trace.bytes());
        }
        if (options.cancel() != null) writer.writeMessage(2, ProtoWriter.encodeInboundValue(options.cancel()));
        return writer.toByteArray();
    }

    static native boolean nativeCancelFunctionCall(long callId);

    static native void nativeCompleteHostCall(long callId, byte[] content);

    static native long nativeMediaFromUrl(int kind, String url, String mimeType);

    static native long nativeMediaFromFileContent(
            int kind, String file, String base64, String mimeType);

    static native long nativeMediaFromBase64(int kind, String base64, String mimeType);

    static native String nativeMediaUrl(long key);

    static native String nativeMediaName(long key);

    static native String nativeMediaBase64(long key);

    static native String nativeMediaMimeType(long key);

    static native long nativeHandleClone(long key);

    static native void nativeHandleRelease(long key);

    static native void nativeEnvSet(String name, String value);

    static native void nativeEnvUnset(String name);

    public static void initFromBytecode(byte[] bytecode) {
        nativeInitFromBytecode(
                bytecode,
                null,
                BamlVersion.BRIDGE_RUNTIME_VERSION,
                BamlVersion.TOOLCHAIN_VERSION);
    }

    public static void initFromBytecode(byte[] bytecode, String embeddedBamlToml) {
        nativeInitFromBytecode(
                bytecode,
                embeddedBamlToml,
                BamlVersion.BRIDGE_RUNTIME_VERSION,
                BamlVersion.TOOLCHAIN_VERSION);
    }

    public static String getToolchainVersion() {
        return BamlVersion.TOOLCHAIN_VERSION;
    }

    public static String getBridgeRuntimeVersion() {
        return BamlVersion.BRIDGE_RUNTIME_VERSION;
    }

    public static Object callSync(String fqn, String[] names, Object[] args) {
        return callSync(fqn, names, args, null, null);
    }

    public static Object callHandleSync(
            BamlHandle handle, String[] names, Object[] args, BamlType returnDesc) {
        return callHandleSync(handle, names, args, returnDesc, null);
    }
    public static Object callHandleSync(BamlHandle handle, String[] names, Object[] args, BamlType returnDesc, InvocationOptions controls) {
        Objects.requireNonNull(handle, "handle");
        Objects.requireNonNull(names, "names");
        Objects.requireNonNull(args, "args");
        if (handle.handleType() != BamlHandle.FUNCTION_REF) {
            throw new IllegalArgumentException(
                    "expected a FUNCTION_REF handle, received " + handle.handleType());
        }
        if (names.length != args.length) {
            throw new IllegalArgumentException("function handle argument names and values differ in length");
        }
        long callId = newCallId();
        try (var encoding = new baml_bridge.internal.EncodingScope()) {
            byte[] request = ProtoWriter.encodeHandleCallFunctionArgs(handle.key(), names, args, callId, prepareInvocation(callId, controls));
            byte[] response = nativeCallSync(request); encoding.submitted();
            return decodeResult(response, returnDesc);
        } finally { nativeReleaseCallId(callId); }
    }

    public static CompletableFuture<Object> callHandleAsync(BamlHandle handle, String[] names, Object[] args, BamlType returnDesc, InvocationOptions controls) {
        if (handle.handleType() != BamlHandle.FUNCTION_REF) throw new IllegalArgumentException("expected a live BAML callable");
        long callId = newCallId();
        CompletableFuture<byte[]> raw = new CompletableFuture<>();
        PENDING.put(callId, raw);
        CancellableCall result = new CancellableCall(callId);
        try (var encoding = new baml_bridge.internal.EncodingScope()) { nativeCallAsync(callId, ProtoWriter.encodeHandleCallFunctionArgs(handle.key(), names, args, callId, prepareInvocation(callId, controls))); encoding.submitted(); }
        catch (Throwable error) { nativeReleaseCallId(callId); PENDING.remove(callId); raw.completeExceptionally(error); }
        raw.whenComplete((bytes, error) -> { if (error != null) result.completeExceptionally(error); else { try { result.complete(decodeResult(bytes, returnDesc)); } catch (Throwable failure) { result.completeExceptionally(mapAsyncFailure(failure)); } } });
        return result;
    }

    public static BamlHandle bamlClosureHandle(Object callable) {
        if (callable != null && Proxy.isProxyClass(callable.getClass())
                && Proxy.getInvocationHandler(callable) instanceof BamlClosure owner) {
            owner.handle().key();
            return owner.handle();
        }
        return null;
    }

    public static DynamicTarget callableTarget(Object callable) {
        BamlHandle handle = bamlClosureHandle(callable);
        if (handle == null) throw new IllegalArgumentException("target must be a live returned BAML callable");
        return DynamicTarget.callable(handle);
    }
    public static Object invoke(DynamicTarget target, Map<String,Object> arguments, BamlTypes types, InvocationOptions controls) {
        String[] names = arguments.keySet().toArray(String[]::new);
        Object[] values = java.util.Arrays.stream(names).map(arguments::get).toArray();
        if (target.handle != null) { if (types != null && !types.isEmpty()) throw new IllegalArgumentException("specialized callable rejects type bindings"); return callHandleSync(target.handle, names, values, null, controls); }
        return callSync(target.name, names, values, null, controls, types);
    }
    public static CompletableFuture<Object> invokeAsync(DynamicTarget target, Map<String,Object> arguments, BamlTypes types, InvocationOptions controls) {
        String[] names = arguments.keySet().toArray(String[]::new);
        Object[] values = java.util.Arrays.stream(names).map(arguments::get).toArray();
        if (target.handle != null) { if (types != null && !types.isEmpty()) throw new IllegalArgumentException("specialized callable rejects type bindings"); return callHandleAsync(target.handle, names, values, null, controls); }
        return callAsync(target.name, names, values, null, controls, types);
    }

    private record BamlClosure(BamlHandle handle, String[] names, BamlType returnDesc) implements InvocationHandler {
        @Override public Object invoke(Object proxy, java.lang.reflect.Method method, Object[] arguments) throws Throwable {
                    if (method.getDeclaringClass() == Object.class) {
                        return switch (method.getName()) {
                            case "toString" -> "BAML closure " + handle.key();
                            case "hashCode" -> System.identityHashCode(proxy);
                            case "equals" -> proxy == arguments[0];
                            default -> throw new UnsupportedOperationException(method.toString());
                        };
                    }
                    boolean callSurface = !method.isDefault()
                            || method.getName().equals("call")
                            || method.getName().equals("callAsync");
                    if (!callSurface) {
                        return InvocationHandler.invokeDefault(proxy, method, arguments);
                    }
                    Object[] supplied = arguments == null ? new Object[0] : arguments;
                    InvocationOptions controls = null;
                    if (supplied.length == names.length + 1) { controls = (InvocationOptions) supplied[names.length]; supplied = java.util.Arrays.copyOf(supplied, names.length); }
                    if (supplied.length != names.length) {
                        throw new IllegalArgumentException(
                                "BAML closure expected "
                                        + names.length
                                        + " arguments, received "
                                        + supplied.length);
                    }
                    return method.getName().equals("callAsync") ? callHandleAsync(handle, names, supplied, returnDesc, controls) : callHandleSync(handle, names, supplied, returnDesc, controls);
        }
    }

    public static <T> T bamlClosure(
            Class<T> callableType, BamlHandle handle, String[] names, BamlType returnDesc) {
        Objects.requireNonNull(callableType, "callableType");
        Objects.requireNonNull(handle, "handle");
        Objects.requireNonNull(names, "names");
        if (handle.handleType() != BamlHandle.FUNCTION_REF) {
            throw new IllegalArgumentException(
                    "expected a FUNCTION_REF handle, received " + handle.handleType());
        }
        ClassLoader loader = callableType.getClassLoader() != null
                ? callableType.getClassLoader()
                : BamlFfi.class.getClassLoader();
        Object proxy =
                Proxy.newProxyInstance(
                        loader,
                        new Class<?>[] {callableType},
                        new BamlClosure(handle, names, returnDesc));
        return callableType.cast(proxy);
    }

    public static Object callSync(String fqn, String[] names, Object[] args, BamlType returnDesc) {
        return callSync(fqn, names, args, returnDesc, null);
    }

    public static Object callSync(
            String fqn, String[] names, Object[] args, BamlType returnDesc, InvocationOptions ctx) {
        return callSync(fqn, names, args, returnDesc, ctx, null);
    }

    public static Object callSync(
            String fqn,
            String[] names,
            Object[] args,
            BamlType returnDesc,
            InvocationOptions ctx,
            BamlTypes typeArgs) {
        long callId = newCallId();
        try (var encoding = new baml_bridge.internal.EncodingScope()) {
            byte[] request =
                    ProtoWriter.encodeNamedCallFunctionArgs(
                            fqn, names, args, callId, typeArgs, prepareInvocation(callId, ctx));
            byte[] response = nativeCallSync(request); encoding.submitted();
            return decodeResult(response, boundReturn(returnDesc, typeArgs));
        } finally {
            nativeReleaseCallId(callId);
        }
    }

    private static BamlType boundReturn(BamlType returnDesc, BamlTypes typeArgs) {
        return returnDesc == null || typeArgs == null || typeArgs.isEmpty()
                ? returnDesc
                : returnDesc.substitute(typeArgs.asMap());
    }

    public static CompletableFuture<Object> callAsync(String fqn, String[] names, Object[] args) {
        return callAsync(fqn, names, args, null, null);
    }

    public static CompletableFuture<Object> callAsync(
            String fqn, String[] names, Object[] args, BamlType returnDesc) {
        return callAsync(fqn, names, args, returnDesc, null);
    }

    public static CompletableFuture<Object> callAsync(
            String fqn, String[] names, Object[] args, BamlType returnDesc, InvocationOptions ctx) {
        return callAsync(fqn, names, args, returnDesc, ctx, null);
    }

    public static CompletableFuture<Object> callAsync(
            String fqn,
            String[] names,
            Object[] args,
            BamlType returnDesc,
            InvocationOptions ctx,
            BamlTypes typeArgs) {
        long callId = newCallId();
        CompletableFuture<byte[]> raw = new CompletableFuture<>();
        PENDING.put(callId, raw);
        CancellableCall result = new CancellableCall(callId);
        BamlType boundReturn = boundReturn(returnDesc, typeArgs);
        try (var encoding = new baml_bridge.internal.EncodingScope()) {
            byte[] request =
                    ProtoWriter.encodeNamedCallFunctionArgs(
                            fqn, names, args, callId, typeArgs, prepareInvocation(callId, ctx));
            nativeCallAsync(callId, request); encoding.submitted();
        } catch (Throwable t) {
            nativeReleaseCallId(callId);
            if (PENDING.remove(callId) != null) {
                raw.completeExceptionally(t);
            }
        }
        raw.whenComplete(
                (bytes, err) -> {
                    if (err != null) {
                        result.completeExceptionally(err);
                    } else {
                        try {
                            result.complete(decodeResult(bytes, boundReturn));
                        } catch (Throwable t) {
                            result.completeExceptionally(mapAsyncFailure(t));
                        }
                    }
                });
        return result;
    }

    private static final class CancellableCall extends CompletableFuture<Object> {
        private final long callId;

        CancellableCall(long callId) {
            this.callId = callId;
        }

        @Override
        public boolean cancel(boolean mayInterruptIfRunning) {
            nativeCancelFunctionCall(callId);
            return super.cancel(mayInterruptIfRunning);
        }

        @Override
        public Object join() {
            try {
                return super.join();
            } catch (CancellationException e) {
                throw unwrapCancellation(e);
            }
        }

        @Override
        public Object get() throws InterruptedException, ExecutionException {
            try {
                return super.get();
            } catch (CancellationException e) {
                throw unwrapCancellation(e);
            }
        }

        @Override
        public Object get(long timeout, TimeUnit unit)
                throws InterruptedException, ExecutionException, TimeoutException {
            try {
                return super.get(timeout, unit);
            } catch (CancellationException e) {
                throw unwrapCancellation(e);
            }
        }

        @Override
        public Object getNow(Object valueIfAbsent) {
            try {
                return super.getNow(valueIfAbsent);
            } catch (CancellationException e) {
                throw unwrapCancellation(e);
            }
        }

        private static CancellationException unwrapCancellation(CancellationException wrapped) {
            return wrapped.getCause() instanceof BamlCancelledError cancelled ? cancelled : wrapped;
        }
    }

    private static Throwable mapAsyncFailure(Throwable t) {
        if (t instanceof BamlPanic panic && CANCELLED_PANIC_CLASS.equals(panic.class_name())) {
            return BamlTraceback.splice(
                    new BamlCancelledError(panic.value(), panic.baml_trace(), panic.class_name()),
                    panic.baml_trace());
        }
        return t;
    }

    static void completeCall(long callId, byte[] resultEnvelope) {
        CompletableFuture<byte[]> future = PENDING.remove(callId);
        if (future != null) {
            future.complete(resultEnvelope);
        }
    }

    static void unhandledSpawnError(byte[] errorEnvelope, boolean cancelled) {
        UnhandledSpawnErrors.report(errorEnvelope, cancelled);
    }

    static void hostRelease(long key, long count) {
        HostCalls.release(key, count);
    }

    private static final class HostFrame {
        final baml_bridge.internal.InvocationFrames.Frame active;
        volatile java.util.concurrent.CompletableFuture<?> pending;
        final java.util.concurrent.atomic.AtomicBoolean cancelled = new java.util.concurrent.atomic.AtomicBoolean();
        HostFrame(long key, byte[] cancel) { active = new baml_bridge.internal.InvocationFrames.Frame(new BamlHandle(key, 19), ProtoReader.decodeValue(new baml_bridge.internal.WireReader(cancel), false)); }
    }
    private static final ConcurrentHashMap<Long, HostFrame> HOST_FRAMES = new ConcurrentHashMap<>();

    static void hostCancel(long callId) {
        HostFrame frame = HOST_FRAMES.get(callId);
        if (frame != null) { frame.cancelled.set(true); var pending = frame.pending; if (pending != null) pending.cancel(true); }
    }

    static void hostDispatch(long hostValueKey, long callId, byte[] bamlToHostCall, long effectiveState, byte[] effectiveCancel) {
        HostFrame frame;
        try {
            frame = new HostFrame(effectiveState, effectiveCancel);
        } catch (Throwable malformed) {
            complete(callId, ProtoWriter.hostCallBridgeFailure(
                    "the Java bridge could not read the host call's invocation: " + HostCalls.describe(malformed)));
            return;
        }
        HOST_FRAMES.put(callId, frame);
        try {
            HOST_DISPATCH_EXECUTOR.execute(() -> {
                if (frame.cancelled.get()) { complete(callId, ProtoWriter.hostCallBridgeFailure("host call cancelled before it started")); return; }
                baml_bridge.internal.InvocationFrames.CURRENT.set(frame.active);
                try { runHostDispatch(hostValueKey, callId, bamlToHostCall); }
                finally { baml_bridge.internal.InvocationFrames.CURRENT.remove(); }
            });
        } catch (Throwable t) {
            complete(callId, ProtoWriter.hostCallBridgeFailure("the Java bridge could not schedule the host call: " + t));
        }
    }

    private static void runHostDispatch(long hostValueKey, long callId, byte[] bamlToHostCall) {
        if (!(HostCalls.lookup(hostValueKey) instanceof BamlTypedCallable typed)) {
            complete(callId, ProtoWriter.hostCallBridgeFailure("no Java host callable is registered for the dispatched key"));
            return;
        }
        HostCalls.Bound bound = HostCalls.bind(typed, bamlToHostCall);
        if (bound instanceof HostCalls.Bound.Refused refused) {
            complete(callId, refused.completion());
            return;
        }
        HostCalls.Bound.Call call = (HostCalls.Bound.Call) bound;
        BamlType returnDesc = typed.returnDesc();
        BamlType throwsDesc = typed.functionType().functionThrows();
        Object result;
        try {
            result = call.adapter().invoke(typed.callable(), call.args().positional, call.args().optional);
        } catch (Throwable thrown) {
            completeEncoded(callId, () -> HostCalls.failedCompletion(thrown, throwsDesc));
            return;
        }
        if (result instanceof CompletableFuture<?> future) {
            HostFrame frame = HOST_FRAMES.get(callId);
            if (frame != null) { frame.pending = future; if (frame.cancelled.get()) future.cancel(true); }
            future.whenComplete(
                    (value, err) -> completeEncoded(
                            callId,
                            () -> err != null
                                    ? HostCalls.failedCompletion(err, throwsDesc)
                                    : HostCalls.returnedCompletion(value, returnDesc)));
        } else {
            completeEncoded(callId, () -> HostCalls.returnedCompletion(result, returnDesc));
        }
    }

    private static void completeEncoded(long callId, java.util.function.Supplier<HostCalls.Completion> completion) {
        try (EncodingScope encoding = new EncodingScope()) {
            HostCalls.Completion done;
            try {
                done = completion.get();
            } catch (Throwable bridgeFault) {
                done = new HostCalls.Completion(ProtoWriter.hostCallBridgeFailure(
                        "the Java bridge could not complete the host call: " + HostCalls.describe(bridgeFault)), false);
            }
            if (complete(callId, done.bytes()) && done.carriesReferences()) {
                encoding.submitted();
            }
        }
    }

    private static boolean complete(long callId, byte[] completion) {
        try {
            nativeCompleteHostCall(callId, completion);
            return true;
        } catch (Throwable ignored) {
            return false;
        } finally {
            HostFrame frame = HOST_FRAMES.remove(callId);
            if (frame != null) frame.active.state().close();
        }
    }

    private static Object decodeResult(byte[] response, BamlType returnDesc) {
        return ProtoReader.decodeOutboundResult(response, returnDesc);
    }

    private static long newCallId() {
        long id = nativeNewCallId();
        if (id == 0) throw new IllegalStateException("Could not allocate a BAML invocation");
        return id;
    }
}
