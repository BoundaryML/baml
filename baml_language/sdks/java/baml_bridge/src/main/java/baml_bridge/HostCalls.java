package baml_bridge;

import baml_bridge.internal.EncodingScope;
import baml_bridge.internal.HostAdapter;
import baml_bridge.internal.ProtoReader;
import baml_bridge.internal.ProtoWriter;
import java.util.List;
import java.util.Objects;
import java.util.concurrent.CompletionException;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;

public final class HostCalls {
    private HostCalls() {}

    private static final ConcurrentHashMap<Long, Registered> HOST_VALUES = new ConcurrentHashMap<>();

    private static final AtomicLong HOST_VALUE_KEY = new AtomicLong(1);

    private record Registered(Object value, long count) {
        Registered {
            assert count != 0 : "a registered host value has a reference out";
        }

        Registered sentAgain() {
            return new Registered(value, count + 1);
        }

        Registered givenBack(long given) {
            return Long.compareUnsigned(count, given) > 0 ? new Registered(value, count - given) : null;
        }
    }

    public static long registerCallable(BamlTypedCallable callable) {
        Objects.requireNonNull(callable, "callable");
        return register(callable);
    }

    private static long registerThrowable(Throwable error) {
        return register(error);
    }

    private static long register(Object value) {
        long key = HOST_VALUE_KEY.getAndIncrement();
        HOST_VALUES.put(key, new Registered(value, 1));
        EncodingScope.onRollback(() -> release(key, 1));
        return key;
    }

    public static void sendAgain(long key) {
        if (HOST_VALUES.computeIfPresent(key, (k, held) -> held.sentAgain()) == null) {
            throw new ProtoWriter.WireFaultException(
                    "host value " + Long.toUnsignedString(key) + " is no longer registered", null);
        }
        EncodingScope.onRollback(() -> release(key, 1));
    }

    public static Object lookup(long key) {
        Registered held = HOST_VALUES.get(key);
        return held == null ? null : held.value();
    }

    public static boolean holds(Object value) {
        return HOST_VALUES.values().stream()
                .map(Registered::value)
                .anyMatch(held -> held == value
                        || (held instanceof BamlTypedCallable typed && typed.callable() == value));
    }

    public static void release(long key, long count) {
        HOST_VALUES.computeIfPresent(key, (k, held) -> held.givenBack(count));
    }

    public sealed interface Bound permits Bound.Call, Bound.Refused {
        record Call(HostAdapter adapter, ProtoReader.HostCallArgs args) implements Bound {}

        record Refused(byte[] completion) implements Bound {}
    }

    public static Bound bind(BamlTypedCallable typed, byte[] bamlToHostCall) {
        HostAdapter adapter = HostAdapter.of(typed.callable());
        if (adapter == null) {
            return new Bound.Refused(ProtoWriter.hostCallBridgeFailure(
                    "the registered host callable is not callable: " + typed.callable().getClass().getName()));
        }
        ProtoReader.HostCallArgs args;
        try {
            args = ProtoReader.decodeBamlToHostCall(
                    bamlToHostCall, typed.positionalDescs(), typed.optionalNames(), typed.optionalDescs());
        } catch (Throwable undecodable) {
            return new Bound.Refused(ProtoWriter.hostCallBridgeFailure(
                    "the Java bridge could not decode the callback's arguments: " + describe(undecodable)));
        }
        String refusal = argumentRefusal(typed, adapter, args);
        if (refusal != null) {
            return new Bound.Refused(ProtoWriter.hostCallBridgeFailure(
                    "the Java bridge could not pass the callback's arguments: " + refusal));
        }
        return new Bound.Call(adapter, args);
    }

    private static String argumentRefusal(BamlTypedCallable typed, HostAdapter adapter, ProtoReader.HostCallArgs args) {
        int declared = typed.positionalDescs().length;
        if (args.positional.size() != declared) {
            return "the callable's type has " + declared + " positional parameters, but the engine passed "
                    + args.positional.size();
        }
        List<String> optionalNames = List.of(typed.optionalNames());
        for (String name : args.optional.keySet()) {
            if (!optionalNames.contains(name)) {
                return "the callable's type has no optional parameter `" + name + "`";
            }
        }
        return adapter.refusal(args.positional.size(), typed.optionalNames());
    }

    public static Completion returnedCompletion(Object value, BamlType returnDesc) {
        return encodeOutcome(
                value,
                returnDesc,
                ProtoWriter::hostCallReturned,
                "the callable's return value does not inhabit its declared type: ");
    }

    public static Completion failedCompletion(Throwable error, BamlType throwsDesc) {
        Throwable cause = unwrapCompletion(error);
        String doesNotFit = "the callable's thrown value does not inhabit its declared throws type: ";
        if (cause instanceof BamlPanic panic) {
            return encodeOutcome(panic.value(), BamlType.UNKNOWN, ProtoWriter::hostCallThrown, doesNotFit);
        }
        if (cause instanceof BamlCancelledError cancelled) {
            return encodeOutcome(cancelled.value(), BamlType.UNKNOWN, ProtoWriter::hostCallThrown, doesNotFit);
        }
        if (cause instanceof BamlError bamlError) {
            return encodeOutcome(bamlError.value(), throwsDesc, ProtoWriter::hostCallThrown, doesNotFit);
        }
        if (cause instanceof BamlTypeMismatchError mismatch) {
            return encodeOutcome(mismatch.value(), throwsDesc, ProtoWriter::hostCallThrown, doesNotFit);
        }
        long handleKey = registerThrowable(cause);
        String className = cause.getClass().getSimpleName();
        String message = cause.getMessage() != null ? cause.getMessage() : cause.toString();
        return new Completion(
                ProtoWriter.hostCallRaised(className, message, renderTraceback(cause), handleKey), true);
    }

    public record Completion(byte[] bytes, boolean carriesReferences) {}

    private static Completion encodeOutcome(
            Object value,
            BamlType slot,
            java.util.function.Function<byte[], byte[]> outcome,
            String doesNotFit) {
        byte[] payload;
        try {
            payload = ProtoWriter.encodeResult(value, slot);
        } catch (ProtoWriter.WireFaultException cannotCarry) {
            return new Completion(ProtoWriter.hostCallBridgeFailure(cannotCarry.getMessage()), false);
        } catch (IllegalArgumentException misfit) {
            return new Completion(ProtoWriter.hostCallContractViolation(doesNotFit + misfit.getMessage()), false);
        } catch (Throwable bridgeFault) {
            return new Completion(ProtoWriter.hostCallBridgeFailure(
                    "the Java bridge could not encode the callable's value: " + describe(bridgeFault)), false);
        }
        return new Completion(outcome.apply(payload), true);
    }

    static String describe(Throwable error) {
        return error.getClass().getSimpleName() + ": " + error.getMessage();
    }

    private static String renderTraceback(Throwable error) {
        java.io.StringWriter sw = new java.io.StringWriter();
        try (java.io.PrintWriter pw = new java.io.PrintWriter(sw)) {
            error.printStackTrace(pw);
        }
        return sw.toString();
    }

    private static Throwable unwrapCompletion(Throwable err) {
        Throwable cause = err;
        while (cause instanceof CompletionException && cause.getCause() != null) {
            cause = cause.getCause();
        }
        return cause;
    }
}
