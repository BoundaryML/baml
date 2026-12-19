package baml_bridge.internal;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class BamlTraceback {
    private static final Pattern TRACE_LINE =
            Pattern.compile("File \"(?<file>.*)\", line (?<line>\\d+), in (?<func>.*)");

    private static final String DECLARING_CLASS = "<baml>";

    private BamlTraceback() {}

    public static <T extends Throwable> T splice(T exc, List<String> trace) {
        if (exc == null || trace == null || trace.isEmpty()) {
            return exc;
        }
        try {
            List<StackTraceElement> baml = new ArrayList<>();
            for (String line : trace) {
                StackTraceElement frame = parseFrame(line);
                if (frame != null) {
                    baml.add(frame);
                }
            }
            if (baml.isEmpty()) {
                return exc;
            }
            Collections.reverse(baml);
            StackTraceElement[] real = exc.getStackTrace();
            StackTraceElement[] merged = new StackTraceElement[baml.size() + real.length];
            for (int i = 0; i < baml.size(); i++) {
                merged[i] = baml.get(i);
            }
            System.arraycopy(real, 0, merged, baml.size(), real.length);
            exc.setStackTrace(merged);
        } catch (RuntimeException ignored) {
        }
        return exc;
    }

    private static StackTraceElement parseFrame(String line) {
        if (line == null) {
            return null;
        }
        Matcher m = TRACE_LINE.matcher(line.trim());
        if (!m.matches()) {
            return null;
        }
        int lineNo;
        try {
            lineNo = Integer.parseInt(m.group("line"));
        } catch (NumberFormatException e) {
            return null;
        }
        if (lineNo < 1) {
            lineNo = 1;
        }
        String file = m.group("file");
        String func = m.group("func");
        String declaringClass;
        String methodName;
        int dot = func.lastIndexOf('.');
        if (dot >= 0) {
            declaringClass = func.substring(0, dot);
            methodName = func.substring(dot + 1);
        } else {
            declaringClass = DECLARING_CLASS;
            methodName = func;
        }
        return new StackTraceElement(declaringClass, methodName, file, lineNo);
    }
}
